//! `GET /api/sessions/{sid}/view?agent=` over the in-process daemon (the
//! `session_brief.rs` boot shape) with SYNTHETIC session rows seeded straight
//! into the kb's `index.db` and synthetic captures written under the corpus.
//!
//! What these are FOR: the wire contract of an `?agent=` read. The turns are
//! the subagent's own, under the same window grammar; the `subagent` member
//! says which agent and whether its text was there; an unknown agent is a 404
//! in the problem format; a request without `agent` carries no such member;
//! and a segmented session is read through its chain. The lookup and the
//! undo of the capture cap are pinned in kb-core's `sessions::subagent_view`.
use crate::common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ServerSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::sessions::{
    parse_subagent_jsonl, render_sidecar_text_block, replace_sidecar_text_block,
    replace_subagents_block,
};
use kb_core::storage::sqlite::{Db, SessionRow};
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const FIXTURE_TOKEN: &str = "test-token-session-subagent-view-fixture";

async fn boot() -> (tempfile::TempDir, std::net::SocketAddr, KbPaths) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();

    let daemon_name = format!(
        "test-session-subagent-view-{}",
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
        sessions: Default::default(),
        terminal: Default::default(),
        dispatch: Default::default(),
        reader: Default::default(),
        guest: Default::default(),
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

/// GET `path`; returns (status, content type, parsed body, raw body).
async fn get(addr: std::net::SocketAddr, path: &str) -> (u16, String, Value, String) {
    let resp = reqwest::Client::new()
        .get(url(addr, path))
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body = resp.text().await.unwrap();
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    (status, content_type, v, body)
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

/// The main transcript of every capture here: one prompt, one answer.
fn main_transcript(n: u32) -> String {
    [
        json!({"type": "user", "uuid": format!("{n:08x}-0000-4000-8000-00000000000a"),
               "message": {"role": "user", "content": "delegate the widget work"}}),
        json!({"type": "assistant", "uuid": format!("{n:08x}-0000-4000-8000-00000000000b"),
               "requestId": format!("main-{n}"),
               "message": {"role": "assistant", "content": [
                   {"type": "text", "text": "the main thread answer"}]}}),
    ]
    .iter()
    .map(|v| format!("{v}\n"))
    .collect()
}

/// A Claude Code sidecar of `agent`: a prompt, a call with its result, and
/// `answer` as the final text. `n` keeps the record uuids apart.
fn sidecar(agent: &str, n: u32, answer: &str) -> String {
    let uuid = |k: u32| format!("{n:08x}-0000-4000-8000-{k:012x}");
    [
        json!({"isSidechain": true, "agentId": agent, "type": "user", "uuid": uuid(1),
               "message": {"role": "user", "content": "find the widget"}}),
        json!({"isSidechain": true, "agentId": agent, "type": "assistant", "uuid": uuid(2),
               "requestId": format!("{agent}-{n}-1"),
               "message": {"role": "assistant", "content": [
                   {"type": "tool_use", "id": format!("tu-{n}"), "name": "Read",
                    "input": {"file_path": "/work/widget.py"}}]}}),
        json!({"isSidechain": true, "agentId": agent, "type": "user", "uuid": uuid(3),
               "message": {"role": "user", "content": [
                   {"type": "tool_result", "tool_use_id": format!("tu-{n}"),
                    "content": "widget body"}]}}),
        json!({"isSidechain": true, "agentId": agent, "type": "assistant", "uuid": uuid(4),
               "requestId": format!("{agent}-{n}-2"),
               "message": {"role": "assistant", "content": [{"type": "text", "text": answer}]}}),
    ]
    .iter()
    .map(|v| format!("{v}\n"))
    .collect()
}

/// Write a capture as `kb sessions capture` shapes it: the main `<pre>`, a
/// digest row for every sidecar in `rows`, and the stored text of those in
/// `with_text` (a row outside it is a capture from before the text block).
fn write_capture(
    tmp: &tempfile::TempDir,
    source_relative: &str,
    main: &str,
    rows: &[(&str, &str)],
    with_text: &[&str],
) {
    let esc = main
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let base = format!("<html><body><pre>{esc}</pre>\n</body></html>");
    let digests: Vec<_> = rows
        .iter()
        .map(|(id, raw)| parse_subagent_jsonl(raw, id))
        .collect();
    let html = replace_subagents_block(&base, &digests);
    let texts: Vec<(String, String)> = rows
        .iter()
        .filter(|(id, _)| with_text.contains(id))
        .map(|(id, raw)| (id.to_string(), raw.to_string()))
        .collect();
    let html = replace_sidecar_text_block(&html, render_sidecar_text_block(&texts));
    let path = tmp.path().join("corpus").join(source_relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, html).unwrap();
}

fn keys(v: &Value) -> Vec<&str> {
    let mut k: Vec<&str> = v
        .as_object()
        .expect("a JSON object")
        .keys()
        .map(String::as_str)
        .collect();
    k.sort_unstable();
    k
}

fn prose(turns: &Value) -> Vec<&str> {
    turns
        .as_array()
        .expect("a turn list")
        .iter()
        .flat_map(|t| t["items"].as_array().expect("items"))
        .filter(|i| i["item"] == "Prose")
        .map(|i| i["text"].as_str().expect("prose text"))
        .collect()
}

#[tokio::test]
async fn an_agent_read_serves_that_subagents_turns() {
    let (tmp, addr, paths) = boot().await;
    let r = row("art-sub1", "sub-1", 1_000);
    let a1 = sidecar("a1", 1, "The widget is fine.");
    let a2 = sidecar("a2", 2, "never stored");
    write_capture(
        &tmp,
        &r.source_relative,
        &main_transcript(1),
        &[("a1", a1.as_str()), ("a2", a2.as_str())],
        &["a1"],
    );
    open_db(&paths).sessions_upsert(&r).unwrap();

    // The rows an `agent` value names: `agent_id` of `fields=subagents`.
    let (status, _, rows, _) = get(addr, "/api/sessions/sub-1/view?fields=subagents").await;
    assert_eq!(status, 200);
    let ids: Vec<&str> = rows["subagents"]
        .as_array()
        .expect("subagent rows")
        .iter()
        .map(|s| s["agent_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["a1", "a2"]);

    // Without `agent`: the main turns and no `subagent` member at all.
    let (status, _, main, main_raw) =
        get(addr, "/api/sessions/sub-1/view?fields=turns&turns=all").await;
    assert_eq!(status, 200);
    assert_eq!(
        prose(&main["turns"]),
        vec!["delegate the widget work", "the main thread answer"]
    );
    assert!(!main_raw.contains("\"subagent\""), "{main_raw}");
    assert!(
        main_raw.ends_with(r#""scrubbed":false,"redactions":0}"#),
        "nothing follows the last member: {main_raw}"
    );

    // With `agent`: the same object, built from the sidecar, plus `subagent`.
    let (status, _, sub, sub_raw) = get(
        addr,
        "/api/sessions/sub-1/view?fields=turns&turns=all&agent=a1",
    )
    .await;
    assert_eq!(status, 200, "{sub_raw}");
    assert_eq!(
        sub["subagent"],
        json!({"agent": "a1", "available": true, "truncated": false})
    );
    let mut expected = keys(&main);
    expected.push("subagent");
    expected.sort_unstable();
    assert_eq!(keys(&sub), expected, "today's members plus one");
    assert_eq!(sub["grammar"], "session-view/1");
    assert_eq!(sub["session_id"], "sub-1");
    assert_eq!(sub["kb"], "smoke");
    assert_eq!(sub["artifact_id"], "art-sub1");
    assert_eq!(
        prose(&sub["turns"]),
        vec!["find the widget", "The widget is fine."]
    );
    assert_eq!(sub["turns"].as_array().unwrap().len(), 3);
    assert_eq!(sub["turns_total"], 3);
    assert_eq!(sub["turns_returned"], 3);
    assert_eq!(sub["turns"][0]["id"], "t-000000010000");
    assert_eq!(keys(&sub["turns"][0]), keys(&main["turns"][0]));

    // The same input gives the same turn ids.
    let (_, _, again, again_raw) = get(
        addr,
        "/api/sessions/sub-1/view?fields=turns&turns=all&agent=a1",
    )
    .await;
    assert_eq!(again_raw, sub_raw);
    assert_eq!(again["turns"], sub["turns"]);

    // Other `fields` values are ignored and `turns` windows as it always does.
    let (status, _, last, _) = get(
        addr,
        "/api/sessions/sub-1/view?fields=header,subagents,stats,conversation&turns=1&agent=a1",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(keys(&last), keys(&sub));
    assert_eq!(prose(&last["turns"]), vec!["The widget is fine."]);
    assert_eq!(last["turns_total"], 3);
    assert_eq!(last["turns_returned"], 1);

    // `lean` still picks the shape of the turns.
    let (status, _, lean, _) = get(
        addr,
        "/api/sessions/sub-1/view?fields=turns,lean&turns=all&agent=a1",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(lean["subagent"], sub["subagent"]);
    assert_eq!(
        prose(&lean["turns"]),
        vec!["find the widget", "The widget is fine."]
    );
    assert!(lean["turns"][0].get("raw_lines").is_none());
    assert!(lean.get("side_lanes").is_none());
}

#[tokio::test]
async fn a_row_without_text_is_unavailable_and_an_unknown_agent_is_a_404() {
    let (tmp, addr, paths) = boot().await;
    let r = row("art-sub2", "sub-2", 2_000);
    let a1 = sidecar("a1", 1, "stored");
    let a2 = sidecar("a2", 2, "never stored");
    write_capture(
        &tmp,
        &r.source_relative,
        &main_transcript(2),
        &[("a1", a1.as_str()), ("a2", a2.as_str())],
        &["a1"],
    );
    open_db(&paths).sessions_upsert(&r).unwrap();

    let (status, _, older, raw) = get(addr, "/api/sessions/sub-2/view?fields=turns&agent=a2").await;
    assert_eq!(status, 200, "{raw}");
    assert_eq!(
        older["subagent"],
        json!({"agent": "a2", "available": false, "truncated": false})
    );
    assert_eq!(older["turns"], json!([]));
    assert_eq!(older["turns_total"], 0);
    assert_eq!(older["turns_returned"], 0);

    for path in [
        "/api/sessions/sub-2/view?fields=turns&agent=nobody",
        "/api/sessions/sub-2/view?fields=turns&agent=",
        "/api/sessions/sub-2/view?agent=A1",
    ] {
        let (status, content_type, problem, raw) = get(addr, path).await;
        assert_eq!(status, 404, "{path}: {raw}");
        assert_eq!(content_type, "application/problem+json", "{path}");
        assert_eq!(problem["status"], 404, "{path}");
        assert!(problem.get("turns").is_none(), "{path}");
    }

    // A session with no capture is the route's own 404, agent or not.
    let (status, content_type, _, _) =
        get(addr, "/api/sessions/no-such-session/view?agent=a1").await;
    assert_eq!(status, 404);
    assert_eq!(content_type, "application/problem+json");
}

/// A segmented session lists the sidecars of every part, so `agent` is
/// looked up across the chain, and a sidecar two parts hold is read from the
/// later one.
#[tokio::test]
async fn a_segmented_session_reads_its_subagents_across_the_chain() {
    let (tmp, addr, paths) = boot().await;
    let p1 = row("art-ch1", "chain-s", 1_000);
    let mut p2 = row("art-ch2", "chain-s-p02", 2_000);
    p2.segment_of = Some("chain-s".into());
    p2.segment_idx = Some(2);
    let early = sidecar("early", 1, "only the first part has me");
    let both_old = sidecar("both", 2, "the first part's copy");
    let both_new = sidecar("both", 3, "the later part's copy");
    write_capture(
        &tmp,
        &p1.source_relative,
        &main_transcript(1),
        &[("both", both_old.as_str()), ("early", early.as_str())],
        &["both", "early"],
    );
    let hdr = r#"{"sessionId":"chain-s-p02","type":"adapter-meta","harness":"claude","segmentOf":"chain-s","segmentIdx":2,"rawSessionId":"chain-s"}"#;
    write_capture(
        &tmp,
        &p2.source_relative,
        &format!("{hdr}\n{}", main_transcript(2)),
        &[("both", both_new.as_str())],
        &["both"],
    );
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&p1).unwrap();
        db.sessions_upsert(&p2).unwrap();
    }

    for sid in ["chain-s", "chain-s-p02"] {
        let (status, _, v, raw) = get(
            addr,
            &format!("/api/sessions/{sid}/view?fields=turns&turns=all&agent=early"),
        )
        .await;
        assert_eq!(status, 200, "{sid}: {raw}");
        assert_eq!(v["subagent"]["available"], true, "{sid}");
        assert_eq!(
            prose(&v["turns"]),
            vec!["find the widget", "only the first part has me"],
            "{sid}"
        );

        let (status, _, v, raw) = get(
            addr,
            &format!("/api/sessions/{sid}/view?fields=turns&turns=all&agent=both"),
        )
        .await;
        assert_eq!(status, 200, "{sid}: {raw}");
        assert_eq!(
            prose(&v["turns"]),
            vec!["find the widget", "the later part's copy"],
            "{sid}"
        );
    }
}
