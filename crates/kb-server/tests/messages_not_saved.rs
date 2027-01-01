//! LEAKS: recall, the context pack and the search in past sessions get whole
//! messages. A message can hold a secret, so its text must not be in the file
//! of query vectors that a stop writes and the next start reads.
//!
//! Own test binary on purpose: it sets a process-global variable
//! (`KB_EMBEDDER_BIN`).
#![cfg(unix)]

mod common;

use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;

const FAKE_EMBEDDER: &str = r#"#!/bin/sh
vec=$(awk 'BEGIN{printf "["; for(i=0;i<384;i++){printf "%s%s", (i?",":""), (i==0?"1.0":"0.0")} printf "]"}')
printf '{"kind":"ready","model":"bge-small-en-v1.5","dim":384}\n'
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

fn page(title: &str, category: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <meta name=\"kb-category\" content=\"{category}\"></head>\
         <body><h1>{title}</h1><p>{body}</p></body></html>"
    )
}

/// The answer to `path`, once no part of it is without its vectors.
async fn whole(base: &str, path: &str) -> Value {
    common::poll_until(path, || async {
        let body: Value = reqwest::get(format!("{base}{path}"))
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let whole = body["degraded"].as_array().is_none_or(Vec::is_empty);
        whole.then_some(body)
    })
    .await
}

/// Which memories, not in what order: every vector here is the same one.
fn ids(recall: &Value) -> Vec<String> {
    let hits = recall["hits"].as_array().unwrap().iter();
    let mut ids: Vec<String> = hits
        .map(|h| h["id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn a_message_is_in_no_file_after_a_restart_and_recall_answers_the_same() {
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("fake-embedder.sh");
    std::fs::write(&script, FAKE_EMBEDDER).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("KB_EMBEDDER_BIN", &script);

    let session = "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
        <title>Session transcript s-otter</title>\
        <meta name=\"kb-category\" content=\"memory-session\">\
        <meta name=\"kb-session\" content=\"s-otter\"></head>\
        <body><h1>Session transcript s-otter</h1><pre>\
        {\"type\":\"user\",\"sessionId\":\"s-otter\",\"timestamp\":\"2026-06-01T10:00:00Z\",\
        \"promptSource\":\"typed\",\"message\":{\"role\":\"user\",\"content\":\"count the zigzag\"}}\n\
        </pre></body></html>";
    let trail = page("Marmot Trail", "memory-user", "the zigzag trail");
    let reeds = page("Reed Notes", "memory-user", "reeds by the zigzag river");
    let plain = page("Otter Ledger", "guide", "a zigzag ledger");
    let mut toml = String::from("[defaults]\ndisable_embedder_fallback = true\n");
    for (kb, scope, files) in [
        (
            "mem",
            "memory_scope = \"global\"\n",
            vec![("one.html", trail), ("two.html", reeds)],
        ),
        ("docs", "", vec![("plain.html", plain)]),
        (
            "sess",
            "",
            vec![("session-20260601T100000Z-s-otter.html", session.to_string())],
        ),
    ] {
        let dir = tmp.path().join(kb);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, html) in files {
            std::fs::write(dir.join(name), html).unwrap();
        }
        toml +=
            &format!("[kb.{kb}]\npath = {dir:?}\nembedding_model = \"bge-small-en-v1.5\"\n{scope}");
    }
    let paths = KbPaths::rooted_at(tmp.path(), "leaks");
    paths.ensure_dirs().unwrap();
    let file = paths.embed_cache_file();
    // What the version before this one left behind.
    std::fs::write(
        &file,
        r#"{"version":1,"entries":[{"model":"bge-small-en-v1.5","query":"left-behind","vec":[1.0]}]}"#,
    )
    .unwrap();

    let mut answers = Vec::new();
    for _ in 0..2 {
        let mut config = KbConfig::from_toml_str(&toml).unwrap();
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], common::free_port()));
        config.server.addr = addr.to_string();
        let daemon = kb_server::serve_with_paths(config, paths.config_file(), paths.clone());
        let use_and_stop = async {
            common::wait_http_up(addr).await;
            common::wait_docs_listed(addr, "mem", 2).await;
            common::wait_docs_listed(addr, "docs", 1).await;
            let base = format!("http://{addr}");
            common::poll_until("the captured session", || async {
                let url = format!("{base}/api/sessions?limit=10");
                let body: Value = reqwest::get(url).await.ok()?.json().await.ok()?;
                (!body["sessions"].as_array()?.is_empty()).then_some(())
            })
            .await;
            whole(&base, "/api/search?q=zigzag-typed&scope=all&mode=hybrid").await;
            let recall = "/api/memory/recall?q=zigzag%20said-in-recall&scope=all";
            let answer = whole(&base, recall).await;
            whole(&base, "/api/context?q=zigzag%20said-in-context").await;
            whole(
                &base,
                "/api/sessions/recollect?q=zigzag%20said-in-recollect",
            )
            .await;
            let stop = reqwest::Client::new().post(format!("{base}/api/shutdown"));
            assert_eq!(stop.send().await.unwrap().status(), 202);
            ids(&answer)
        };
        let (stopped, answer) = tokio::join!(daemon, use_and_stop);
        stopped.unwrap();
        assert_eq!(answer.len(), 2, "{answer:?}");
        answers.push(answer);

        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(saved.contains("zigzag-typed"), "a typed search is saved");
        for text in ["said-in", "left-behind"] {
            assert!(!saved.contains(text), "{text} is on the disk");
        }
    }
    assert_eq!(answers[0], answers[1]);
}
