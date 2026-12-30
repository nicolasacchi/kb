//! FILESIDX — the terminal files corpus stays out of federated reads.
//!
//! With `[terminal.files] kb = "files"`, a `scope=all` search and the
//! context pack skip that corpus unless `federated = true` or the request
//! asks for it, by the name of the kb or by its kind (`holds=files`);
//! `scope=one` is unchanged and the skip is never a `degraded[]` entry.
//! Keyword mode, no embedder: every corpus is plain synthetic text.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalFilesSection, TerminalSection,
    UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::BTreeMap;

fn kb_section(path: std::path::PathBuf) -> KbSection {
    KbSection {
        path,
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
        reconcile_secs: None,
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    }
}

struct Stack {
    _tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
}

async fn boot(federated: bool) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    for name in ["alpha", "docs", "files"] {
        let dir = tmp.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("note.md"),
            format!("# Zebrafish in {name}\n\nthe zebrafish swims in the {name} corpus\n"),
        )
        .unwrap();
        kb_map.insert(KbName::new(name).unwrap(), kb_section(dir));
    }
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        ui: UiSection::default(),
        kb: kb_map,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        terminal: TerminalSection {
            files: Some(TerminalFilesSection {
                kb: Some("files".to_string()),
                federated,
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    for name in ["alpha", "docs", "files"] {
        common::wait_docs_listed(addr, name, 1).await;
    }
    Stack { _tmp: tmp, addr }
}

async fn get_json(addr: std::net::SocketAddr, path: &str) -> serde_json::Value {
    let resp = reqwest::Client::new()
        .get(format!("http://{addr}{path}"))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success(), "{path}: {}", resp.status());
    resp.json().await.unwrap()
}

/// Hit kb names in response order.
fn hit_kbs(body: &serde_json::Value) -> Vec<String> {
    body["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["kb"].as_str().unwrap().to_string())
        .collect()
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

#[tokio::test]
async fn scope_all_search_omits_the_files_corpus_by_default() {
    let s = boot(false).await;
    let body = get_json(s.addr, "/api/search?q=zebrafish&scope=all&mode=keyword").await;
    assert_eq!(
        sorted(hit_kbs(&body)),
        vec!["alpha".to_string(), "docs".to_string()],
        "the files corpus must not leak into scope=all: {body}"
    );
    assert!(
        body["degraded"].as_array().is_none_or(|a| a.is_empty()),
        "an excluded corpus is not a degraded one: {body}"
    );
}

#[tokio::test]
async fn the_federated_opt_in_brings_the_files_corpus_back() {
    let s = boot(true).await;
    let body = get_json(s.addr, "/api/search?q=zebrafish&scope=all&mode=keyword").await;
    assert_eq!(
        sorted(hit_kbs(&body)),
        vec!["alpha".to_string(), "docs".to_string(), "files".to_string()],
        "{body}"
    );
}

#[tokio::test]
async fn naming_the_kb_lifts_the_exclusion_and_scope_one_is_unchanged() {
    let s = boot(false).await;
    let named = get_json(
        s.addr,
        "/api/search?q=zebrafish&scope=all&kb=files&mode=keyword",
    )
    .await;
    assert!(hit_kbs(&named).contains(&"files".to_string()), "{named}");
    let one = get_json(
        s.addr,
        "/api/search?q=zebrafish&scope=one&kb=files&mode=keyword",
    )
    .await;
    // A single-kb hit carries no `kb`; the corpus shows in its path.
    let hits = one["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1, "{one}");
    assert!(
        hits[0]["path"].as_str().unwrap().contains("/files/"),
        "{one}"
    );
}

#[tokio::test]
async fn remaining_corpora_keep_their_submission_order_and_attribution() {
    let s = boot(false).await;
    let a = get_json(s.addr, "/api/search?q=zebrafish&scope=all&mode=keyword").await;
    let b = get_json(s.addr, "/api/search?q=zebrafish&scope=all&mode=keyword").await;
    assert_eq!(hit_kbs(&a), hit_kbs(&b), "stable across calls");
    // Equal-score ties break in BTreeMap order: alpha before docs.
    assert_eq!(
        hit_kbs(&a),
        vec!["alpha".to_string(), "docs".to_string()],
        "{a}"
    );
}

#[tokio::test]
async fn the_context_pack_skips_the_files_corpus_unless_federated() {
    let off = boot(false).await;
    let body = get_json(off.addr, "/api/context?q=zebrafish").await;
    assert_eq!(body["artifacts_matched"], 2, "{body}");
    let on = boot(true).await;
    let body = get_json(on.addr, "/api/context?q=zebrafish").await;
    assert_eq!(body["artifacts_matched"], 3, "{body}");
}

/// `holds=` and `except=` choose the corpora before the fan-out: what is left
/// out takes no place among the hits and is not a failed corpus.
#[tokio::test]
async fn holds_and_except_narrow_the_corpora_that_are_asked() {
    let s = boot(true).await;
    for (more, want) in [
        ("&holds=documents", vec!["alpha", "docs"]),
        ("&holds=files", vec!["files"]),
        ("&holds=documents,files&except=alpha", vec!["docs", "files"]),
        ("&except=alpha,docs", vec!["files"]),
        ("&holds=memory", vec![]),
    ] {
        let path = format!("/api/search?q=zebrafish&scope=all&mode=keyword{more}");
        let body = get_json(s.addr, &path).await;
        assert_eq!(sorted(hit_kbs(&body)), want, "{more}: {body}");
        assert!(
            body["degraded"].as_array().is_none_or(|a| a.is_empty()),
            "{more}: a corpus nobody asked for did not fail: {body}"
        );
    }
    let refused = reqwest::get(format!(
        "http://{}/api/search?q=zebrafish&scope=all&holds=notes",
        s.addr
    ))
    .await
    .unwrap();
    assert_eq!(refused.status(), 400);
}

/// KEPTREPL: with the setting off, as it is by default, a search that asks for
/// kept files by their kind gets them, and each says what it is. Every other
/// question still leaves them out.
#[tokio::test]
async fn kept_files_answer_to_their_kind_with_the_setting_off() {
    let s = boot(false).await;
    for (more, want) in [
        ("&holds=documents,files", vec!["alpha", "docs", "files"]),
        ("&holds=files", vec!["files"]),
        ("&holds=documents,files&except=files", vec!["alpha", "docs"]),
        ("&holds=documents", vec!["alpha", "docs"]),
        ("&except=alpha", vec!["docs"]),
        ("", vec!["alpha", "docs"]),
    ] {
        for q in ["zebrafish", ""] {
            let path = format!("/api/search?q={q}&scope=all&mode=keyword{more}");
            let body = get_json(s.addr, &path).await;
            assert_eq!(sorted(hit_kbs(&body)), want, "q={q} {more}: {body}");
            for hit in body["hits"].as_array().unwrap() {
                let kind = if hit["kb"] == "files" {
                    "files"
                } else {
                    "documents"
                };
                assert_eq!(hit["kind"], kind, "q={q} {more}: {hit}");
            }
        }
    }
}
