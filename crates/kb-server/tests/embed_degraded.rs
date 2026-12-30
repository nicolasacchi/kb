//! v0.44 I1 (A3-5) — a dead query embedder must be NAMED in `degraded[]`.
//!
//! The query embed used to be `if let Ok(..) = embed_query(..).await {..}`:
//! an Err was discarded and every vector arm silently fell back to BM25,
//! returning a 200 that still read as hybrid/semantic with `degraded` absent
//! (federated search, memory recall, the /api/context artifact match and
//! sessions recollect). These tests boot a real daemon whose
//! `kb-embedder` is a fake script that embeds documents fine and then — once
//! the flag file appears — answers every embed with an IPC error, and assert
//! the fallback is reported on both routes while the keyword hits survive. The
//! same holds for an embedder that is alive but slower than the caller's
//! `deadline_ms`, on every route that takes one and on `/api/turn`.
//!
//! Own test binary on purpose: it mutates process-global env
//! (`KB_EMBEDDER_BIN`, `KB_FAKE_EMBED_FAIL`, `KB_FAKE_EMBED_SLOW`,
//! `KB_FAKE_EMBED_LOG`).
#![cfg(unix)]

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ServerSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;

const FAKE_EMBEDDER: &str = r#"#!/bin/sh
vec=$(awk 'BEGIN{printf "["; for(i=0;i<384;i++){printf "%s%s", (i?",":""), (i==0?"1.0":"0.0")} printf "]"}')
printf '{"kind":"ready","model":"bge-small-en-v1.5","dim":384}\n'
while IFS= read -r line; do
  case "$line" in
    *'"kind":"shutdown"'*) exit 0 ;;
    *'"kind":"embed"'*)
      rid=$(printf '%s' "$line" | sed 's/.*"req_id":\([0-9][0-9]*\).*/\1/')
      printf '%s\n' "$line" >> "$KB_FAKE_EMBED_LOG"
      if [ -e "$KB_FAKE_EMBED_SLOW" ]; then sleep 4; fi
      if [ -e "$KB_FAKE_EMBED_FAIL" ]; then
        printf '{"kind":"error","req_id":%s,"msg":"fake embedder down"}\n' "$rid"
      else
        printf '{"kind":"embed_ok","req_id":%s,"vectors":[%s]}\n' "$rid" "$vec"
      fi
      ;;
  esac
done
"#;

fn memory_html(title: &str, body: &str) -> String {
    format!(
        r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>{title}</title><meta name="kb-category" content="memory-user"><meta name="kb-salience" content="0.5"></head><body><h1>{title}</h1><p>{body}</p></body></html>"#
    )
}

async fn get_json(addr: std::net::SocketAddr, path: &str) -> serde_json::Value {
    reqwest::Client::new()
        .get(format!("http://{addr}{path}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

/// The search in conversations for `text`: its words are in the list that needs
/// no model, and `class` says what became of the model.
async fn find_in_conversations(addr: std::net::SocketAddr, text: &str, class: &str) {
    let started = std::time::Instant::now();
    let answer = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/find"))
        .json(&serde_json::json!({ "text": text }))
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status().as_u16(), 200);
    let found: serde_json::Value = answer.json().await.unwrap();
    assert_eq!(found["sessions"][0]["session_id"], "s-otter", "{found}");
    assert_eq!(found["partial"], true, "{found}");
    assert!(has_lane(&found, "recollect.vector", class), "{found}");
    assert!(!has_lane(&found, "words", class), "{found}");
    assert_eq!(degraded_kbs(&found), ["sess"], "{found}");
    // One slow embed takes longer than this.
    assert!(started.elapsed().as_millis() < 4_000, "too late: {found}");
}

/// kbs named by any degraded entry.
fn degraded_kbs(body: &serde_json::Value) -> Vec<String> {
    body["degraded"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|d| d["kb"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn has_lane(body: &serde_json::Value, lane: &str, class: &str) -> bool {
    body["degraded"].as_array().is_some_and(|a| {
        a.iter()
            .any(|d| d["lane"] == lane && d["error_class"] == class)
    })
}

/// The budget of the slow-embedder half: shorter than one slow embed (4 s).
const BUDGET_MS: u64 = 3000;

/// `body[rows]` is not empty, and the degraded lanes are exactly `lanes`, each
/// for `timeout`. A lane without `.vector` in it would mean that the keyword
/// query was cut too.
fn assert_answered(body: &serde_json::Value, rows: &str, lanes: &[&str]) {
    let found = body[rows].as_array().map_or(0, Vec::len);
    assert!(found > 0, "no {rows} from the keyword fallback: {body}");
    let named: BTreeSet<(&str, &str)> = body["degraded"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| {
            let of = |key: &str| d[key].as_str().unwrap();
            (of("lane"), of("error_class"))
        })
        .collect();
    let want: BTreeSet<_> = lanes.iter().map(|l| (*l, "timeout")).collect();
    assert_eq!(named, want, "{body}");
}

#[tokio::test]
async fn dead_query_embedder_is_named_in_degraded_for_search_and_recall() {
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("fake-embedder.sh");
    std::fs::write(&script, FAKE_EMBEDDER).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let flag = tmp.path().join("embedder-down.flag");
    std::env::set_var("KB_EMBEDDER_BIN", &script);
    std::env::set_var("KB_FAKE_EMBED_FAIL", &flag);
    let slow_flag = tmp.path().join("embedder-slow.flag");
    std::env::set_var("KB_FAKE_EMBED_SLOW", &slow_flag);
    let log = tmp.path().join("embeds.log");
    std::env::set_var("KB_FAKE_EMBED_LOG", &log);

    let mem = tmp.path().join("mem");
    std::fs::create_dir_all(&mem).unwrap();
    std::fs::write(
        mem.join("one.html"),
        memory_html(
            "Marmot Trail",
            "the marmot prefers a zigzag trail through the reeds",
        ),
    )
    .unwrap();
    std::fs::write(
        mem.join("two.html"),
        memory_html(
            "Reed Notes",
            "reeds grow along the zigzag trail by the river",
        ),
    )
    .unwrap();

    // A plain (non-memory) corpus: /api/context's artifact match skips
    // memory-scoped kbs, and corpora that hold no document.
    let docs = tmp.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(
        docs.join("plain.html"),
        r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>Otter Ledger</title></head><body><h1>Otter Ledger</h1><p>otters keep a ledger of river stones</p></body></html>"#,
    )
    .unwrap();

    // A keyword-only corpus (no embedding_model): answering from BM25 is its
    // configuration, not a degradation, so it must never be named.
    let kw = tmp.path().join("kw");
    std::fs::create_dir_all(&kw).unwrap();
    std::fs::write(
        kw.join("kw.html"),
        memory_html("Heron Log", "the heron stands on one leg by the river"),
    )
    .unwrap();

    // One captured session: recollect asks only corpora that hold transcripts.
    let sess = tmp.path().join("sess");
    std::fs::create_dir_all(&sess).unwrap();
    std::fs::write(
        sess.join("session-20260601T100000Z-s-otter.html"),
        r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>Session transcript s-otter</title><meta name="kb-category" content="memory-session"><meta name="kb-session" content="s-otter"></head><body><h1>Session transcript s-otter</h1><pre>{"type":"user","sessionId":"s-otter","timestamp":"2026-06-01T10:00:00Z","promptSource":"typed","message":{"role":"user","content":"count the otter ledgers"}}
</pre></body></html>"#,
    )
    .unwrap();

    let daemon_name = format!(
        "embdeg-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    let section = |path: std::path::PathBuf, memory_scope: Option<&str>, embeds: bool| KbSection {
        path,
        skip_patterns: Vec::new(),
        ui: UiSection::default(),
        embedding_model: embeds.then(|| "bge-small-en-v1.5".to_string()),
        reranker_model: None,
        chunked_embeddings: false,
        graph_boost: None,
        outbound: None,
        atlas: None,
        templates: BTreeMap::new(),
        memory_scope: memory_scope.map(str::to_string),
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
    };
    kb_map.insert(
        KbName::new("mem").unwrap(),
        section(mem, Some("global"), true),
    );
    kb_map.insert(KbName::new("docs").unwrap(), section(docs, None, true));
    kb_map.insert(KbName::new("sess").unwrap(), section(sess, None, true));
    kb_map.insert(
        KbName::new("kw").unwrap(),
        section(kw, Some("global"), false),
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
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_docs_listed(addr, "mem", 2).await;
    common::wait_docs_listed(addr, "docs", 1).await;
    common::wait_docs_listed(addr, "kw", 1).await;
    common::poll_until("the captured session", || async {
        let sessions = get_json(addr, "/api/sessions?limit=10").await;
        sessions["sessions"]
            .as_array()
            .is_some_and(|s| !s.is_empty())
            .then_some(())
    })
    .await;

    // Control: with a healthy embedder neither route reports a degraded lane.
    let ok_search = get_json(addr, "/api/search?q=zigzag&scope=all&mode=hybrid").await;
    assert!(
        ok_search["hits"].as_array().is_some_and(|h| !h.is_empty()),
        "healthy hybrid search must return hits: {ok_search}"
    );
    assert!(
        !has_lane(&ok_search, "search.vector", "embed"),
        "a healthy embedder must not be reported degraded: {ok_search}"
    );
    let ok_recall = get_json(addr, "/api/memory/recall?q=zigzag&scope=all").await;
    assert!(
        !has_lane(&ok_recall, "recall.vector", "embed"),
        "a healthy embedder must not be reported degraded: {ok_recall}"
    );

    // The embedder dies. Fresh query strings so the query-embed cache cannot
    // answer them.
    std::fs::write(&flag, b"down").unwrap();

    let search = get_json(addr, "/api/search?q=river&scope=all&mode=hybrid").await;
    assert!(
        search["hits"].as_array().is_some_and(|h| !h.is_empty()),
        "keyword fallback must still return the BM25 hits: {search}"
    );
    assert!(
        has_lane(&search, "search.vector", "embed"),
        "federated hybrid search with a dead embedder must name the lane in degraded[]: {search}"
    );

    assert!(
        !degraded_kbs(&search).contains(&"kw".to_string()),
        "a keyword-only corpus is not a degraded one: {search}"
    );

    // v0.44 X6 - the single-kb (scope=one) path used to answer a dead query
    // embedder with a hard problem+json. It must degrade to BM25 and name the
    // lane, like the federated path above.
    let one = reqwest::Client::new()
        .get(format!(
            "http://{addr}/api/search?q=zigzag%20reeds&scope=one&kb=mem&mode=hybrid"
        ))
        .send()
        .await
        .unwrap();
    assert!(
        one.status().is_success(),
        "scope=one with a dead embedder must not be a hard error: {}",
        one.status()
    );
    let one: serde_json::Value = one.json().await.unwrap();
    assert!(
        one["hits"].as_array().is_some_and(|h| !h.is_empty()),
        "scope=one keyword fallback must still return hits: {one}"
    );
    assert!(
        has_lane(&one, "search.vector", "embed"),
        "scope=one with a dead embedder must name search.vector: {one}"
    );

    let recall = get_json(addr, "/api/memory/recall?q=marmot&scope=all").await;
    assert!(
        recall["hits"].as_array().is_some_and(|h| !h.is_empty()),
        "keyword fallback must still return the BM25 memories: {recall}"
    );
    assert!(
        has_lane(&recall, "recall.vector", "embed"),
        "recall with a dead embedder must name the lane in degraded[]: {recall}"
    );
    // Wiring of recall_compose's per-corpus fallback flag: the embedding
    // corpus is named, the keyword-only one is not.
    assert!(
        degraded_kbs(&recall).contains(&"mem".to_string()),
        "the corpus that lost its vector lane must be the one named: {recall}"
    );
    assert!(
        !degraded_kbs(&recall).contains(&"kw".to_string()),
        "a keyword-only corpus is not a degraded one: {recall}"
    );

    // The same dead embedder on the other two vector lanes that used to
    // discard the Err (`if let Ok`): the /api/context artifact match and
    // sessions recollect.
    let ctx = get_json(addr, "/api/context?q=ledger%20stones").await;
    assert!(
        has_lane(&ctx, "artifacts.vector", "embed"),
        "/api/context with a dead embedder must name artifacts.vector: {ctx}"
    );
    let rec = get_json(addr, "/api/sessions/recollect?q=otter%20ledgers").await;
    assert!(
        has_lane(&rec, "recollect.vector", "embed"),
        "recollect with a dead embedder must name recollect.vector: {rec}"
    );
    assert_eq!(
        degraded_kbs(&rec),
        ["sess"],
        "a corpus without transcripts has nothing to degrade: {rec}"
    );

    find_in_conversations(addr, "otter ledgers", "embed").await;

    // A slate to read in the turn below.
    let posted = reqwest::Client::new()
        .post(format!("http://{addr}/api/slates/otters/posts"))
        .json(&serde_json::json!({
            "kind": "ask",
            "line": "which ledger is next?",
            "prov": {"harness": "claude", "session_id": "s-asker"}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(posted.status().as_u16(), 201);

    // The TIMEOUT half: the embedder is alive but slow (4 s per embed, and one
    // at a time) and the caller's budget is shorter than one embed. The embed
    // may only use its share of it, so every route still answers with its
    // keyword hits and names the vector lane, and only that one, `timeout`.
    // Fresh queries again so the embed cache cannot help.
    std::fs::remove_file(&flag).unwrap();
    std::fs::write(&slow_flag, b"slow").unwrap();
    let within_budget = |path: &'static str| async move {
        let started = std::time::Instant::now();
        let body = get_json(addr, &format!("{path}&deadline_ms={BUDGET_MS}")).await;
        // The margin is for the scheduler and the HTTP round trip.
        let limit = std::time::Duration::from_millis(BUDGET_MS + 500);
        assert!(started.elapsed() < limit, "{path}: over budget: {body}");
        body
    };
    let search = within_budget("/api/search?q=sedge%20river&scope=all&mode=hybrid").await;
    assert_answered(&search, "hits", &["search.vector"]);
    let recall = within_budget("/api/memory/recall?q=heron%20marmot&scope=all").await;
    assert_answered(&recall, "hits", &["recall.vector"]);
    assert_eq!(degraded_kbs(&recall), ["mem"], "{recall}");
    let rec = within_budget("/api/sessions/recollect?q=count%20otter").await;
    assert_answered(&rec, "sessions", &["recollect.vector"]);
    find_in_conversations(addr, "count the otter", "timeout").await;
    let vector_lanes = ["recall.vector", "recollect.vector", "artifacts.vector"];
    let ctx = within_budget("/api/context?q=marmot%20otter%20river").await;
    assert_answered(&ctx, "memories", &vector_lanes);
    assert_answered(&ctx, "sessions", &vector_lanes);

    // The per-prompt call: recall, then the pack, then the slate, under one
    // budget.
    let turn =
        within_budget("/api/turn?q=otter%20reeds%20ledger&lanes=recall,context,slate&slate=otters")
            .await;
    assert_answered(&turn, "recalled", &vector_lanes);
    let text = turn["text"].as_str().unwrap();
    assert!(text.contains("1 prior session"), "the context lane: {turn}");
    assert!(text.contains("kb slate otters"), "the slate: {turn}");
    assert!(turn["head_seq"].as_u64().is_some(), "{turn}");
    // The pack did not start the embed of the same text again. The embedder
    // works through its queue one by one, so a second one would be in the log
    // before the answer to a query asked now.
    std::fs::remove_file(&slow_flag).unwrap();
    let healed = get_json(addr, "/api/memory/recall?q=marmot%20healed&scope=all").await;
    assert_answered(&healed, "hits", &[]);
    let log = std::fs::read_to_string(&log).unwrap();
    let asked = log.lines().filter(|l| l.contains("otter reeds ledger"));
    assert_eq!(asked.count(), 1, "one embed per text and turn: {log}");
}
