//! A metadata-only edit must reach recall without waiting for the embedder.
//!
//! `PATCH …/memories/{id}/salience` rewrites the source in place and leaves
//! the rest to the watcher. The vectors are made from the body text, which
//! such an edit does not touch, yet every patched file used to be embedded
//! again, one at a time: after a burst of patches recall served the old
//! saliences until the queue drained. These tests take the timing out of it:
//! once the corpus is indexed the (fake) embedder answers every request with
//! an error, so a row can only refresh if the pass does not need it.
//!
//! Own test binary on purpose: it mutates process-global env
//! (`KB_EMBEDDER_BIN`, `KB_FAKE_EMBED_FAIL`).
#![cfg(unix)]

mod common;

use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use std::os::unix::fs::PermissionsExt;

const FAKE_EMBEDDER: &str = r#"#!/bin/sh
vec=$(awk 'BEGIN{printf "["; for(i=0;i<384;i++){printf "%s%s", (i?",":""), (i==0?"1.0":"0.0")} printf "]"}')
printf '{"kind":"ready","model":"bge-small-en-v1.5","dim":384}\n'
while IFS= read -r line; do
  case "$line" in
    *'"kind":"shutdown"'*) exit 0 ;;
    *'"kind":"embed"'*)
      rid=$(printf '%s' "$line" | sed 's/.*"req_id":\([0-9][0-9]*\).*/\1/')
      if [ -e "$KB_FAKE_EMBED_FAIL" ]; then
        printf '{"kind":"error","req_id":%s,"msg":"fake embedder down"}\n' "$rid"
      else
        printf '{"kind":"embed_ok","req_id":%s,"vectors":[%s]}\n' "$rid" "$vec"
      fi
      ;;
  esac
done
"#;

const MEMORIES: usize = 6;

async fn get_json(addr: std::net::SocketAddr, path: &str) -> serde_json::Value {
    reqwest::get(format!("http://{addr}{path}"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn metadata_edits_reach_recall_without_the_embedder() {
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("fake-embedder.sh");
    std::fs::write(&script, FAKE_EMBEDDER).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let down = tmp.path().join("embedder-down.flag");
    std::env::set_var("KB_EMBEDDER_BIN", &script);
    std::env::set_var("KB_FAKE_EMBED_FAIL", &down);

    let mem = tmp.path().join("mem");
    std::fs::create_dir_all(&mem).unwrap();
    // Backdated, so the rewrite is newer in whole seconds and the reconcile
    // pass can heal a missed live event (invariants doc, "SAME-SECOND rewrite").
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    for i in 0..MEMORIES {
        let p = mem.join(format!("m{i}.html"));
        std::fs::write(
            &p,
            format!(
                r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>Memory {i}</title><meta name="kb-category" content="memory-user"><meta name="kb-salience" content="0.9"></head><body><h1>Memory {i}</h1><p>the marmot number {i} prefers a zigzag trail</p></body></html>"#
            ),
        )
        .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    let daemon_name = format!("metaedit-{}", std::process::id());
    let cfg = KbConfig::from_toml_str(&format!(
        r#"
[daemon]
name = "{daemon_name}"
[defaults]
disable_embedder_fallback = true
[indexer]
reconcile_secs = 5
[kb.mem]
path = "{}"
memory_scope = "global"
embedding_model = "bge-small-en-v1.5"
"#,
        mem.display()
    ))
    .unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_docs_listed(addr, "mem", MEMORIES).await;

    let recall = "/api/memory/recall?q=marmot&scope=all&limit=20";
    let hits = |v: &serde_json::Value| v["hits"].as_array().cloned().unwrap_or_default();
    let ids: Vec<String> = hits(&get_json(addr, recall).await)
        .iter()
        .map(|h| h["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), MEMORIES, "every memory must be recallable");

    std::fs::write(&down, b"down").unwrap();

    let client = reqwest::Client::new();
    for id in &ids {
        let res = client
            .patch(format!("http://{addr}/api/kb/mem/memories/{id}/salience"))
            .json(&serde_json::json!({"salience": 0.6}))
            .send()
            .await
            .unwrap();
        assert!(res.status().is_success(), "{}", res.status());
    }
    common::poll_until("recall to serve every patched salience", || async {
        let hits = hits(&get_json(addr, recall).await);
        (hits.len() == MEMORIES
            && hits
                .iter()
                .all(|h| (h["salience"].as_f64().unwrap_or(0.0) - 0.6).abs() < 1e-6))
        .then_some(())
    })
    .await;

    // The sibling edit: `patch_meta` (tags) goes through the same pass.
    let id = &ids[0];
    let res = client
        .patch(format!("http://{addr}/api/kb/mem/artifacts/{id}/meta"))
        .json(&serde_json::json!({"tags": ["trail"]}))
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success(), "{}", res.status());
    common::poll_until("the patched tag to be indexed", || async {
        let doc = get_json(addr, &format!("/api/kb/mem/docs/{id}")).await;
        doc["tags"]
            .as_array()
            .is_some_and(|t| t.iter().any(|t| t == "trail"))
            .then_some(())
    })
    .await;
}
