//! BGEM3: the model of a corpus was changed for one of the same width. Until
//! `kb reindex` has made the vectors again, the two kinds are not compared:
//! every search by meaning answers by words and says why.
//!
//! Own test binary on purpose: it sets a process-global variable
//! (`KB_EMBEDDER_BIN`), once and to the same value for every test in it.
#![cfg(unix)]

mod common;

use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::Ordering;

/// Every text gets the same vector: here only counts whether it is used.
const FAKE_EMBEDDER: &str = r#"#!/bin/sh
vec=$(awk 'BEGIN{ printf "[1.0"; for (i = 1; i < 1024; i++) printf ",0.0"; printf "]" }')
printf '{"kind":"ready","model":"bge-m3","dim":1024}\n'
while IFS= read -r line; do
  case "$line" in
    *'"kind":"shutdown"'*) exit 0 ;;
    *'"kind":"embed"'*)
      rid=$(printf '%s' "$line" | sed 's/.*"req_id":\([0-9][0-9]*\).*/\1/')
      printf '{"kind":"embed_ok","req_id":%s,"vectors":[%s]}\n' "$rid" "$vec"
      ;;
  esac
done
"#;

const PAGES: [&str; 3] = ["Harbour", "Orchard", "Lantern"];

async fn json_of(url: String) -> Value {
    let resp = reqwest::get(&url).await.unwrap();
    assert!(resp.status().is_success(), "{url}: {}", resp.status());
    resp.json().await.unwrap()
}

/// Why `lane` of `kb` gave no answer by meaning; `None` when it did.
fn missed(body: &Value, kb: &str, lane: &str) -> Option<String> {
    let mut lanes = body["degraded"].as_array()?.iter();
    let lane = lanes.find(|d| d["kb"] == kb && d["lane"] == lane)?;
    Some(lane["error_class"].as_str()?.to_string())
}

#[tokio::test]
async fn a_corpus_with_vectors_of_another_model_answers_by_words_until_it_is_reindexed() {
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("fake-embedder.sh");
    std::fs::write(&script, FAKE_EMBEDDER).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("KB_EMBEDDER_BIN", &script);

    let daemon_name = format!("re-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut toml =
        format!("[daemon]\nname = \"{daemon_name}\"\n[defaults]\nembedding_model = \"bge-m3\"\n");
    for (kb, category, extra) in [
        ("notes", "research", ""),
        ("facts", "memory-fact", "memory_scope = \"global\"\n"),
    ] {
        let dir = tmp.path().join(kb);
        std::fs::create_dir_all(&dir).unwrap();
        for page in PAGES {
            let html = format!(
                "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{page}</title>\
                 <meta name=\"kb-category\" content=\"{category}\"></head>\
                 <body><h1>{page}</h1><p>All about the {page} of this place.</p></body></html>"
            );
            std::fs::write(dir.join(format!("{page}.html")), html).unwrap();
        }
        toml.push_str(&format!("[kb.{kb}]\npath = {dir:?}\n{extra}"));
    }
    let cfg = KbConfig::from_toml_str(&toml).unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task, handles) = kb_server::serve_on_random_port_with_handles(cfg, paths)
        .await
        .expect("serve");
    let at = |path: &str| format!("http://{addr}/api/{path}");
    let names = ["notes", "facts"].map(|kb| KbName::new(kb).unwrap());
    let all_current = || async {
        for name in &names {
            let ctx = handles.get(name).unwrap();
            let docs = ctx.storage.count_rows().await.ok()?;
            let bge_m3 = kb_core::embed::model_info("bge-m3").unwrap();
            let (behind, _) = ctx.storage.vectors_behind(bge_m3).await.ok()?;
            if docs != PAGES.len() as u64 || behind != 0 {
                return None;
            }
        }
        Some(())
    };
    common::poll_until("every page to have its vector", all_current).await;

    let one = at("search?kb=notes&q=orchard&mode=hybrid");
    let all = at("search?scope=all&q=orchard&mode=semantic");
    let recall = at("memory/recall?q=orchard");
    let id = {
        let docs = json_of(at("kb/notes/docs?limit=10")).await;
        docs[0]["id"].as_str().unwrap().to_string()
    };
    let similar = at(&format!("kb/notes/atlas/similar/{id}"));

    // As the daemon finds a corpus that was indexed with bge-large when it
    // starts with bge-m3 in kb.toml.
    for name in &names {
        let ctx = handles.get(name).unwrap();
        let docs = json_of(at(&format!("kb/{name}/docs?limit=10"))).await;
        let made_by = docs.as_array().unwrap().iter().map(|d| {
            let id = d["id"].as_str().unwrap().to_string();
            (id, Some("bge-large-en-v1.5".to_string()))
        });
        let made_by = made_by.collect::<Vec<_>>();
        assert_eq!(made_by.len(), PAGES.len());
        ctx.storage.index_docs(Vec::new(), made_by).await.unwrap();
        ctx.vectors_current.store(false, Ordering::Relaxed);
    }

    for (url, lane, kb) in [
        (&one, "search.vector", "notes"),
        (&all, "search.vector", "notes"),
        (&recall, "recall.vector", "facts"),
    ] {
        let body = json_of(url.clone()).await;
        assert_eq!(
            missed(&body, kb, lane).as_deref(),
            Some("reembed"),
            "{url}: {body}"
        );
        // The words still find it, and only what has the words.
        let hits = body["hits"].as_array().unwrap();
        assert!(!hits.is_empty(), "{url}: {body}");
        assert!(
            hits.iter().all(|h| h["title"] == "Orchard"),
            "{url}: {body}"
        );
    }
    let body = json_of(similar.clone()).await;
    assert_eq!(body["reason"], "re-embedding", "{body}");
    assert_eq!(body["neighbors"], json!([]));
    let kbs = json_of(at("kbs")).await;
    for kb in kbs.as_array().unwrap() {
        assert_eq!(kb["vectors_behind"], PAGES.len(), "{kb}");
    }

    // A plain reindex, without `re_embed`, is enough: it makes the vectors
    // again that are not from the model in use.
    for name in &names {
        let url = at(&format!("kb/{name}/reindex"));
        let resp = reqwest::Client::new().post(url).send().await.unwrap();
        assert!(resp.status().is_success(), "{}", resp.status());
    }
    common::poll_until("every vector to be made again", all_current).await;

    for (url, by_meaning) in [(&one, true), (&all, true), (&recall, false)] {
        let body = json_of(url.clone()).await;
        assert!(body["degraded"].is_null(), "{url}: {body}");
        let hits = body["hits"].as_array().unwrap();
        let of_notes = hits.iter().filter(|h| h["kb"] != "facts").count();
        // By meaning every page is near. Recall shows one of several memories
        // that say the same, so there only the lane counts.
        assert!(!by_meaning || of_notes == PAGES.len(), "{url}: {body}");
    }
    let body = json_of(similar).await;
    assert!(body["reason"].is_null(), "{body}");
    let kbs = json_of(at("kbs")).await;
    for kb in kbs.as_array().unwrap() {
        assert!(kb.get("vectors_behind").is_none(), "{kb}");
    }
}
