//! BRIEF13 HTTP tests: `GET /api/sessions/{sid}/brief` (kb-session-brief/1)
//! over the in-process daemon (the `session_card.rs` boot shape) with
//! SYNTHETIC session rows seeded straight into the kb's `index.db` and
//! synthetic captures written under the corpus.
//!
//! What these are FOR: the wire contract of the brief - per-lane content,
//! the budget (clamp, truncation flags, `budget_exceeded`), quote-only
//! (every string is a stored value or a fixed label), chain and
//! newest-capture scoping, the live-only answer, the off-loopback scrub
//! floor, lane-wise degrade, byte-identical repeat reads, and server-side
//! id-prefix resolution. The pure budgeter and `text` goldens are pinned in
//! kb-core's `sessions::session_brief` unit tests.
use crate::common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ServerSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::storage::sqlite::{
    Db, SessionCommitRow, SessionDecisionRow, SessionFileRow, SessionRow,
};
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const FIXTURE_TOKEN: &str = "test-token-session-brief-fixture";

async fn boot() -> (tempfile::TempDir, std::net::SocketAddr, KbPaths) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();

    let daemon_name = format!(
        "test-session-brief-{}",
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

async fn get_json(
    client: &reqwest::Client,
    addr: std::net::SocketAddr,
    path: &str,
) -> (u16, Value, String) {
    let resp = client.get(url(addr, path)).send().await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.bytes().await.unwrap();
    let body = String::from_utf8(bytes.to_vec()).unwrap();
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    (status, v, body)
}

fn row(artifact_id: &str, sid: &str, started_at: i64) -> SessionRow {
    SessionRow {
        artifact_id: artifact_id.into(),
        session_id: sid.into(),
        started_at,
        ended_at: started_at + 600,
        message_count: 4,
        first_user_prompt: Some("stored first prompt".into()),
        source_relative: format!("sessions/session-{started_at}-{sid}.html"),
        title: Some("stored title".into()),
        cwd: Some("/work/alpha".into()),
        harness: "claude".into(),
        last_assistant_text: Some("stored closing prose".into()),
        user_turns: 2,
        ..Default::default()
    }
}

fn file_row(artifact_id: &str, sid: &str, path: &str, action: &str) -> SessionFileRow {
    SessionFileRow {
        artifact_id_session: artifact_id.into(),
        session_id: sid.into(),
        path: path.into(),
        basename: path.rsplit('/').next().unwrap_or(path).to_string(),
        action: action.into(),
        in_corpus: false,
        target_kb: None,
        target_artifact_id: None,
        via_subagent: false,
    }
}

fn commit_row(
    artifact_id: &str,
    sid: &str,
    seq: i64,
    sha: &str,
    subject: &str,
) -> SessionCommitRow {
    SessionCommitRow {
        artifact_id_session: artifact_id.into(),
        session_id: sid.into(),
        seq,
        kind: "commit".into(),
        sha: Some(sha.into()),
        subject: Some(subject.into()),
        sha_full: None,
        repo_root: None,
        resolved: false,
        author: None,
        parents: None,
        trailers: None,
    }
}

fn decision_row(
    artifact_id: &str,
    sid: &str,
    seq: i64,
    prompt: &str,
    answer: &str,
) -> SessionDecisionRow {
    SessionDecisionRow {
        artifact_id_session: artifact_id.into(),
        session_id: sid.into(),
        seq,
        kind: "question".into(),
        prompt: prompt.into(),
        answer: Some(answer.into()),
    }
}

fn open_db(paths: &KbPaths) -> Db {
    Db::open(&paths.kb_sqlite(&KbName::new("smoke").unwrap())).unwrap()
}

fn drop_table(paths: &KbPaths, table: &str) {
    let path = paths.kb_sqlite(&KbName::new("smoke").unwrap());
    let conn = rusqlite::Connection::open(&path).expect("raw open");
    conn.execute_batch(&format!("DROP TABLE {table}"))
        .expect("drop table");
}

/// Write a minimal capture envelope (`<pre>` = the escaped JSONL).
fn write_capture(tmp: &tempfile::TempDir, source_relative: &str, jsonl: &str) {
    let esc = jsonl
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let path = tmp.path().join("corpus").join(source_relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("<html><body><pre>{esc}</pre></body></html>")).unwrap();
}

fn uu(n: u32) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}
fn ts(n: u32) -> String {
    format!("2026-01-01T{:02}:{:02}:00Z", (n / 60) % 24, n % 60)
}
fn t_user(n: u32, text: &str) -> String {
    json!({"type":"user","uuid":uu(n),"timestamp":ts(n),
        "message":{"role":"user","content":text}})
    .to_string()
}
fn t_asst(n: u32, text: &str) -> String {
    json!({"type":"assistant","uuid":uu(n),"timestamp":ts(n),"requestId":format!("r{n}"),
        "message":{"role":"assistant","content":[{"type":"text","text":text}]}})
    .to_string()
}
fn t_ask(n: u32, q: &str, options: &[&str]) -> String {
    let opts: Vec<Value> = options.iter().map(|o| json!({"label": o})).collect();
    json!({"type":"assistant","uuid":uu(n),"timestamp":ts(n),"requestId":format!("r{n}"),
        "message":{"role":"assistant","content":[{"type":"tool_use","id":format!("tu{n}"),
            "name":"AskUserQuestion",
            "input":{"questions":[{"question":q,"header":"Q","multiSelect":false,"options":opts}]}}]}})
    .to_string()
}
fn t_ask_answer(n: u32, q: &str, answer: &str) -> String {
    json!({"type":"user","uuid":uu(n),"timestamp":ts(n),
        "toolUseResult":{"answers":{q: answer},"questions":[{"question":q}]},
        "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":format!("tu{}", n - 1),
            "content":format!("Your questions have been answered: \"{q}\"=\"{answer}\".")}]}})
    .to_string()
}
fn t_stop(reason: &str) -> String {
    json!({"type":"system","stopReason":reason}).to_string()
}

const OPENING: &str = "Please fix the flaky parser test";
const CLOSING: &str = "I fixed the flaky parser test by pinning the clock in the fixture.";

async fn brief(
    client: &reqwest::Client,
    addr: std::net::SocketAddr,
    sid: &str,
    query: &str,
) -> (u16, Value, String) {
    get_json(client, addr, &format!("/api/sessions/{sid}/brief{query}")).await
}

fn seed_lane_session(tmp: &tempfile::TempDir, paths: &KbPaths, sid: &str) {
    let r = row(&format!("art-{sid}"), sid, 1_000);
    write_capture(
        tmp,
        &r.source_relative,
        &[t_user(1, OPENING), t_asst(2, CLOSING), t_stop("end_turn")].join("\n"),
    );
    let mut db = open_db(paths);
    db.sessions_upsert(&r).unwrap();
    let art = format!("art-{sid}");
    db.session_files_replace(
        &art,
        &[
            file_row(&art, sid, "/work/alpha/a-edit.rs", "edit"),
            file_row(&art, sid, "/work/alpha/b-write.rs", "write"),
            file_row(&art, sid, "/work/alpha/c-read.rs", "read"),
        ],
    )
    .unwrap();
    db.session_commits_replace(
        &art,
        &[commit_row(&art, sid, 1, "abc1234def", "fix parser clock")],
    )
    .unwrap();
    db.session_decisions_replace(&art, &[decision_row(&art, sid, 1, "Which db?", "sqlite")])
        .unwrap();
}

/// Per-lane content over a real capture on disk: did / decided / closed /
/// lineage / live / pointers.
#[tokio::test]
async fn lanes_carry_the_stored_values() {
    let (tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    seed_lane_session(&tmp, &paths, "lane-1");
    let (status, b, _) = brief(&client, addr, "lane-1", "").await;
    assert_eq!(status, 200, "{b}");
    assert_eq!(b["schema"], "kb-session-brief/1");
    assert_eq!(b["session_id"], "lane-1");
    assert_eq!(b["kb"], "smoke");
    assert_eq!(b["artifact_id"], "art-lane-1");
    assert_eq!(b["budget"], 4000);
    assert_eq!(b["budget_exceeded"], false);
    assert_eq!(b["scrubbed"], false);
    assert!(b.get("capture_pending").is_none(), "{b}");

    assert_eq!(b["header"]["display_name"], "stored title");
    assert_eq!(b["header"]["harness"], "claude");

    let did = &b["did"];
    assert_eq!(did["available"], true, "{did}");
    assert_eq!(did["opening"]["text"], OPENING);
    assert!(did["opening"]["turn_id"]
        .as_str()
        .unwrap()
        .starts_with("t-"));
    assert_eq!(did["user_turns"], 1);
    assert_eq!(did["files_total"], 3);
    assert_eq!(did["files_wrote"], 1);
    assert_eq!(did["files_edited"], 1);
    assert_eq!(did["files_read"], 1);
    assert_eq!(
        did["files"],
        json!([
            {"path": "/work/alpha/b-write.rs", "action": "write"},
            {"path": "/work/alpha/a-edit.rs", "action": "edit"},
            {"path": "/work/alpha/c-read.rs", "action": "read"},
        ])
    );
    assert_eq!(did["files_truncated"], false);
    assert_eq!(did["commits_total"], 1);
    assert_eq!(did["commits"][0]["subject"], "fix parser clock");
    assert_eq!(did["commits"][0]["sha"], "abc1234def");
    assert_eq!(did["verdict"], "not_extracted");

    assert_eq!(
        b["decided"],
        json!({"available": true,
               "items": [{"kind": "question", "prompt": "Which db?", "answer": "sqlite"}],
               "total": 1, "truncated": false})
    );

    let closed = &b["closed"];
    assert_eq!(closed["available"], true, "{closed}");
    assert_eq!(closed["text"], CLOSING);
    assert_eq!(closed["stop_reason"], "end_turn");
    assert_eq!(closed["source"], "view");
    assert_eq!(closed["text_truncated"], false);
    assert!(closed["turn_id"].as_str().unwrap().starts_with("t-"));

    assert_eq!(b["open"]["available"], true);
    assert_eq!(b["open"]["pending_asks"], json!([]));
    assert_eq!(b["open"]["pending_asks_total"], 0);

    assert_eq!(b["lineage"]["available"], true);
    assert_eq!(b["lineage"]["segment_total"], 0);
    assert_eq!(b["lineage"]["child_total"], 0);
    assert_eq!(b["live"], json!({"available": false, "reason": "not live"}));

    let (_, card, _) = get_json(&client, addr, "/api/sessions/lane-1/card").await;
    assert_eq!(
        b["pointers"],
        json!({"resume": card["summary"]["resume"],
               "card_url": "/api/sessions/lane-1/card",
               "view_url": "/api/sessions/lane-1/view"})
    );

    let text = b["text"].as_str().unwrap();
    assert!(
        text.starts_with("kb-session-brief/1 lane-1 (kb smoke)\n"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "closed (turn {}, stop end_turn): {CLOSING}\n",
            closed["turn_id"].as_str().unwrap()
        )),
        "{text}"
    );
    assert!(
        text.contains("decided (1):\n  - [question] Which db? -> sqlite\n"),
        "{text}"
    );
    assert!(
        text.contains("  - write /work/alpha/b-write.rs\n"),
        "{text}"
    );
    assert!(
        text.contains("  - commit abc1234 fix parser clock\n"),
        "{text}"
    );
    assert!(
        text.ends_with("view: /api/sessions/lane-1/view\n"),
        "{text}"
    );
}

/// An unanswered AskUserQuestion is an open pending ask; an answered one is
/// a decision of the transcript, not an open item.
#[tokio::test]
async fn pending_asks_are_open_and_answered_asks_are_not() {
    let (tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let pending = row("art-ask-p", "ask-pending", 1_000);
    write_capture(
        &tmp,
        &pending.source_relative,
        &[
            t_user(1, "set up the store"),
            t_ask(2, "Which db?", &["Postgres", "SQLite"]),
        ]
        .join("\n"),
    );
    let answered = row("art-ask-a", "ask-answered", 2_000);
    write_capture(
        &tmp,
        &answered.source_relative,
        &[
            t_user(1, "set up the store"),
            t_ask(2, "Which db?", &["Postgres", "SQLite"]),
            t_ask_answer(3, "Which db?", "SQLite"),
            t_asst(4, "Using SQLite for the store as you picked."),
        ]
        .join("\n"),
    );
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&pending).unwrap();
        db.sessions_upsert(&answered).unwrap();
    }
    let (status, b, _) = brief(&client, addr, "ask-pending", "").await;
    assert_eq!(status, 200, "{b}");
    let asks = b["open"]["pending_asks"].as_array().unwrap();
    assert_eq!(asks.len(), 1, "{b}");
    assert_eq!(asks[0]["kind"], "ask");
    assert_eq!(asks[0]["q"], "Which db?");
    assert_eq!(asks[0]["options"], json!(["Postgres", "SQLite"]));
    assert!(asks[0]["turn_id"].as_str().unwrap().starts_with("t-"));
    assert_eq!(b["open"]["pending_asks_total"], 1);
    assert!(b["text"]
        .as_str()
        .unwrap()
        .contains("open asks (1):\n  - [ask] Which db? [Postgres | SQLite] (turn t-"));

    let (status, b, _) = brief(&client, addr, "ask-answered", "").await;
    assert_eq!(status, 200, "{b}");
    assert_eq!(b["open"]["pending_asks"], json!([]), "{b}");
    assert_eq!(b["open"]["pending_asks_total"], 0);
    assert!(!b["text"].as_str().unwrap().contains("open asks"));
}

/// Budget grammar: default, clamp low/high, garbage.
#[tokio::test]
async fn budget_defaults_and_clamps() {
    let (tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    seed_lane_session(&tmp, &paths, "bud-1");
    for (q, want) in [
        ("", 4000),
        ("?budget=1", 500),
        ("?budget=999999", 32000),
        ("?budget=x", 4000),
        ("?budget=1200", 1200),
    ] {
        let (status, b, _) = brief(&client, addr, "bud-1", q).await;
        assert_eq!(status, 200, "{q}: {b}");
        assert_eq!(b["budget"], want, "{q}");
    }
}

/// Truncation at the smallest budget: flags set, `text` within the budget,
/// header and pointers always present, totals stay exact, and the JSON lists
/// are exactly what the text shows.
#[tokio::test]
async fn small_budget_truncates_with_flags_and_never_overflows() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-big", "big-1", 1_000)).unwrap();
        let files: Vec<SessionFileRow> = (0..60)
            .map(|i| {
                file_row(
                    "art-big",
                    "big-1",
                    &format!("/work/alpha/file-{i:02}.rs"),
                    "edit",
                )
            })
            .collect();
        db.session_files_replace("art-big", &files).unwrap();
        let decisions: Vec<SessionDecisionRow> = (0..12)
            .map(|i| {
                decision_row(
                    "art-big",
                    "big-1",
                    i + 1,
                    &format!("question number {i}?"),
                    &format!("answer {i}"),
                )
            })
            .collect();
        db.session_decisions_replace("art-big", &decisions).unwrap();
        let commits: Vec<SessionCommitRow> = (0..9)
            .map(|i| {
                commit_row(
                    "art-big",
                    "big-1",
                    i + 1,
                    &format!("deadbeef{i:02}"),
                    &format!("commit subject {i}"),
                )
            })
            .collect();
        db.session_commits_replace("art-big", &commits).unwrap();
    }
    let (status, b, _) = brief(&client, addr, "big-1", "?budget=500").await;
    assert_eq!(status, 200, "{b}");
    let text = b["text"].as_str().unwrap();
    assert!(
        text.chars().count() <= 500,
        "{} chars: {text}",
        text.chars().count()
    );
    assert_eq!(b["budget_exceeded"], false);
    assert!(text.starts_with("kb-session-brief/1 big-1"), "{text}");
    assert!(text.contains("card: /api/sessions/big-1/card\n"), "{text}");
    assert!(text.contains("view: /api/sessions/big-1/view\n"), "{text}");

    assert_eq!(b["did"]["files_total"], 60, "totals stay exact");
    assert_eq!(b["did"]["files_truncated"], true, "{b}");
    assert_eq!(b["decided"]["total"], 12);
    assert_eq!(b["decided"]["truncated"], true, "{b}");
    assert_eq!(b["did"]["commits_total"], 9);
    // The JSON lists are exactly what the text shows.
    let shown_files = text.matches("  - edit /work/alpha/file-").count();
    assert_eq!(shown_files, b["did"]["files"].as_array().unwrap().len());
    let shown_dec = text.matches("  - [question] ").count();
    assert_eq!(shown_dec, b["decided"]["items"].as_array().unwrap().len());
    assert!(
        b["did"]["files"].as_array().unwrap().len() < 60,
        "a 500 budget cannot hold 60 files"
    );
}

/// Even header + pointers overflowing is flagged, never silent; the always
/// shipped lines still ship and every optional lane says why it is absent.
#[tokio::test]
async fn forced_budget_exceeded_is_flagged() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let sid = "x".repeat(200);
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-long", &sid, 1_000)).unwrap();
    }
    let (status, b, _) = brief(&client, addr, &sid, "?budget=500").await;
    assert_eq!(status, 200, "{b}");
    assert_eq!(b["budget_exceeded"], true, "{b}");
    assert!(b["text"].as_str().unwrap().contains(&sid));
    for lane in ["did", "decided", "open", "closed", "lineage"] {
        assert_eq!(b[lane]["available"], false, "{lane}: {b}");
        assert_eq!(b[lane]["reason"], "over budget", "{lane}");
    }
}

/// Quote-only: every string value on the wire is a stored value (maybe
/// ellipsis-truncated) or a fixed label; and the wire names no composed
/// field (`next`, `summary`, `asking`).
#[tokio::test]
async fn every_string_is_a_stored_value_or_a_fixed_label() {
    let (tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let sid = "quote-1";
    let mut r = row("art-quote", sid, 1_000);
    r.title = Some("SENT-title-91".into());
    r.first_user_prompt = Some("SENT-first-prompt-92".into());
    r.last_assistant_text = Some("SENT-stored-close-93".into());
    r.project_slug = Some("sent-slug-94".into());
    let open_text = "SENT-opening-95 please do the thing";
    let close_text = "SENT-closing-96 the thing is done and verified by hand.";
    write_capture(
        &tmp,
        &r.source_relative,
        &[
            t_user(1, open_text),
            t_ask(2, "SENT-question-97?", &["SENT-opt-98", "SENT-opt-99"]),
        ]
        .join("\n"),
    );
    // A second, answered session text for the closing quote.
    let mut r2 = row("art-quote2", "quote-2", 2_000);
    r2.title = Some("SENT-title2-81".into());
    write_capture(
        &tmp,
        &r2.source_relative,
        &[
            t_user(1, open_text),
            t_asst(2, close_text),
            t_stop("end_turn"),
        ]
        .join("\n"),
    );
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&r).unwrap();
        db.sessions_upsert(&r2).unwrap();
        for (art, s) in [("art-quote", sid), ("art-quote2", "quote-2")] {
            db.session_files_replace(
                art,
                &[
                    file_row(art, s, "/SENT-dir/SENT-file-a.rs", "edit"),
                    file_row(art, s, "/SENT-dir/SENT-file-b.rs", "read"),
                ],
            )
            .unwrap();
            db.session_commits_replace(art, &[commit_row(art, s, 1, "5ec0de1", "SENT-subject-71")])
                .unwrap();
            db.session_decisions_replace(
                art,
                &[decision_row(
                    art,
                    s,
                    1,
                    "SENT-dprompt-72",
                    "SENT-danswer-73",
                )],
            )
            .unwrap();
        }
    }
    let haystack = [
        "SENT-title-91",
        "SENT-first-prompt-92",
        "SENT-stored-close-93",
        "sent-slug-94",
        open_text,
        close_text,
        "SENT-question-97?",
        "SENT-opt-98",
        "SENT-opt-99",
        "/SENT-dir/SENT-file-a.rs",
        "/SENT-dir/SENT-file-b.rs",
        "SENT-subject-71",
        "5ec0de1",
        "SENT-dprompt-72",
        "SENT-danswer-73",
        "SENT-title2-81",
        "end_turn",
        "quote-1",
        "quote-2",
        "stored title",
        "claude",
        "smoke",
        "art-quote",
        "art-quote2",
        "edit",
        "read",
        "question",
        "ask",
        "commit",
    ]
    .join("\n");
    // Keys whose values are fixed labels or ids the daemon mints from enums.
    let label_keys = [
        "schema",
        "reason",
        "files_reason",
        "commits_reason",
        "asks_reason",
        "caption",
        "text_url",
        "card_url",
        "view_url",
        "resume",
        "source",
        "state",
        "holder",
        "confidence",
        "verdict",
        "outcome",
        "turn_id",
    ];
    for s in [sid, "quote-2"] {
        let (status, b, _) = brief(&client, addr, s, "").await;
        assert_eq!(status, 200, "{b}");
        let mut seen = 0;
        // The rendered `text` is checked line-wise below; the rest of the
        // wire is walked value by value.
        let mut wire = b.clone();
        wire.as_object_mut().unwrap().remove("text");
        walk(&wire, "", &label_keys, &haystack, &mut seen);
        assert!(
            seen > 10,
            "the walk must actually visit the quotes ({seen})"
        );
        for forbidden in ["next", "summary", "asking"] {
            assert!(
                !has_key(&b, forbidden),
                "composed key {forbidden} on the wire"
            );
        }
        // Every line of `text` is a fixed label plus stored values: each
        // sentinel in it comes from the haystack.
        let text = b["text"].as_str().unwrap();
        for tok in text
            .split(|c: char| c.is_whitespace())
            .filter(|t| t.starts_with("SENT-"))
        {
            let tok = tok.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '?');
            assert!(haystack.contains(tok), "{tok} in text is not stored data");
        }
    }
}

fn walk(v: &Value, key: &str, label_keys: &[&str], hay: &str, seen: &mut usize) {
    match v {
        Value::String(s) => {
            if label_keys.contains(&key) {
                return;
            }
            let q = s.trim_end_matches('…');
            assert!(
                hay.contains(q) || q.is_empty(),
                "string at `{key}` is neither stored data nor a fixed label: {s:?}"
            );
            *seen += 1;
        }
        Value::Array(a) => a.iter().for_each(|x| walk(x, key, label_keys, hay, seen)),
        Value::Object(m) => m
            .iter()
            .for_each(|(k, x)| walk(x, k, label_keys, hay, seen)),
        _ => {}
    }
}

fn has_key(v: &Value, name: &str) -> bool {
    match v {
        Value::Object(m) => m.iter().any(|(k, x)| k == name || has_key(x, name)),
        Value::Array(a) => a.iter().any(|x| has_key(x, name)),
        _ => false,
    }
}

/// A segmented session reads as one logical session: stored rows of every
/// part fold without double counting, the chain is listed, the view spans
/// the chain, and the outcome is quoted from the TAIL part.
#[tokio::test]
async fn a_segmented_chain_reads_as_one_session() {
    let (tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let p1 = row("art-c1", "chain-1", 1_000);
    let mut p2 = row("art-c2", "chain-1-p02", 2_000);
    p2.segment_of = Some("chain-1".into());
    p2.segment_idx = Some(2);
    write_capture(
        &tmp,
        &p1.source_relative,
        &[
            t_user(1, "start the chain work"),
            t_asst(2, "part one is underway with the first slice."),
        ]
        .join("\n"),
    );
    let hdr = r#"{"sessionId":"chain-1-p02","type":"adapter-meta","harness":"claude","segmentOf":"chain-1","segmentIdx":2,"rawSessionId":"chain-1"}"#;
    write_capture(
        &tmp,
        &p2.source_relative,
        &[
            hdr.to_string(),
            t_user(3, "continue the chain work"),
            t_asst(
                4,
                "the tail part closes the chain work with this final answer.",
            ),
            t_stop("end_turn"),
        ]
        .join("\n"),
    );
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&p1).unwrap();
        db.sessions_upsert(&p2).unwrap();
        db.session_files_replace(
            "art-c1",
            &[file_row("art-c1", "chain-1", "/w/shared.rs", "edit")],
        )
        .unwrap();
        db.session_files_replace(
            "art-c2",
            &[
                file_row("art-c2", "chain-1-p02", "/w/shared.rs", "edit"),
                file_row("art-c2", "chain-1-p02", "/w/tail-only.rs", "edit"),
            ],
        )
        .unwrap();
        db.session_commits_replace(
            "art-c1",
            &[commit_row("art-c1", "chain-1", 1, "c0ffee1", "same commit")],
        )
        .unwrap();
        db.session_commits_replace(
            "art-c2",
            &[commit_row(
                "art-c2",
                "chain-1-p02",
                1,
                "c0ffee1",
                "same commit",
            )],
        )
        .unwrap();
        db.session_decisions_replace(
            "art-c1",
            &[decision_row("art-c1", "chain-1", 1, "first?", "one")],
        )
        .unwrap();
        db.session_decisions_replace(
            "art-c2",
            &[decision_row("art-c2", "chain-1-p02", 1, "second?", "two")],
        )
        .unwrap();
    }
    for id in ["chain-1", "chain-1-p02"] {
        let (status, b, _) = brief(&client, addr, id, "").await;
        assert_eq!(status, 200, "{id}: {b}");
        assert_eq!(b["lineage"]["segment_total"], 2, "{b}");
        assert_eq!(
            b["lineage"]["segment_chain"],
            json!(["chain-1", "chain-1-p02"])
        );
        assert_eq!(b["did"]["files_total"], 2, "shared file counted once: {b}");
        assert_eq!(b["did"]["commits_total"], 1, "same sha counted once: {b}");
        assert_eq!(b["decided"]["total"], 2);
        assert_eq!(b["did"]["user_turns"], 2, "the view spans both parts: {b}");
        assert_eq!(
            b["closed"]["text"],
            "the tail part closes the chain work with this final answer."
        );
        assert_eq!(b["closed"]["source"], "view");
        assert_eq!(b["did"]["opening"]["text"], "start the chain work");
    }
}

/// A session known only to the live registry answers 200, marked pending,
/// under the live-status scrub floor.
#[tokio::test]
async fn a_live_only_session_answers_capture_pending() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let resp = client
        .post(url(addr, "/api/sessions/beat"))
        .json(
            &json!({"v":1,"session_id":"live-only-1","harness":"claude","event":"start",
            "at": chrono::Utc::now().to_rfc3339(), "cwd":"/work/alpha"}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let (status, b, body) = brief(&client, addr, "live-only-1", "").await;
    assert_eq!(status, 200, "{b}");
    assert_eq!(b["capture_pending"], true);
    assert_eq!(b["live"]["available"], true, "{b}");
    for lane in ["did", "decided", "open", "closed", "lineage"] {
        assert_eq!(b[lane]["available"], false, "{lane}");
        assert_eq!(b[lane]["reason"], "no capture yet", "{lane}");
    }
    let text = b["text"].as_str().unwrap();
    assert!(text.contains("capture pending: no capture yet\n"), "{text}");
    assert!(text.contains("live: state "), "{text}");
    assert!(
        !body.contains("/work/alpha"),
        "no cwd path on the wire: {body}"
    );
    assert_eq!(b["header"]["project_slug"], "alpha");
}

/// Only the NEWEST capture of a session id is read.
#[tokio::test]
async fn only_the_newest_capture_is_read() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-old", "scope-1", 1_000))
            .unwrap();
        db.sessions_upsert(&row("art-new", "scope-1", 2_000))
            .unwrap();
        db.session_decisions_replace(
            "art-old",
            &[decision_row("art-old", "scope-1", 1, "old q?", "old a")],
        )
        .unwrap();
        db.session_files_replace(
            "art-old",
            &[file_row("art-old", "scope-1", "/w/old.rs", "edit")],
        )
        .unwrap();
        db.session_files_replace(
            "art-new",
            &[
                file_row("art-new", "scope-1", "/w/n1.rs", "edit"),
                file_row("art-new", "scope-1", "/w/n2.rs", "edit"),
                file_row("art-new", "scope-1", "/w/n3.rs", "edit"),
            ],
        )
        .unwrap();
    }
    let (status, b, body) = brief(&client, addr, "scope-1", "").await;
    assert_eq!(status, 200, "{b}");
    assert_eq!(b["artifact_id"], "art-new");
    assert_eq!(b["did"]["files_total"], 3);
    assert_eq!(b["decided"]["total"], 0);
    assert!(
        !body.contains("old q?") && !body.contains("/w/old.rs"),
        "{body}"
    );
}

/// Off loopback every quoted string is scrubbed; loopback is verbatim.
#[tokio::test]
async fn the_scrub_floor_applies_off_loopback_only() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let secret = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-sc", "scrub-1", 1_000))
            .unwrap();
        db.session_decisions_replace(
            "art-sc",
            &[decision_row(
                "art-sc",
                "scrub-1",
                1,
                "which token?",
                &format!("use {secret} please"),
            )],
        )
        .unwrap();
    }
    let (status, local, local_body) = brief(&client, addr, "scrub-1", "").await;
    assert_eq!(status, 200);
    assert_eq!(local["scrubbed"], false);
    assert!(
        local_body.contains(secret),
        "loopback is verbatim: {local_body}"
    );

    let resp = client
        .get(url(addr, "/api/sessions/scrub-1/brief"))
        .header("X-Forwarded-For", "8.8.8.8")
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let remote_body = resp.text().await.unwrap();
    let remote: Value = serde_json::from_str(&remote_body).unwrap();
    assert_eq!(remote["scrubbed"], true);
    assert!(
        !remote_body.contains(secret),
        "off loopback is scrubbed: {remote_body}"
    );
    assert!(remote["decided"]["items"][0]["answer"]
        .as_str()
        .unwrap()
        .contains("redacted"));
    assert!(!remote["text"].as_str().unwrap().contains(secret));
}

/// Off loopback a bearer token is required.
#[tokio::test]
async fn a_non_loopback_caller_needs_a_token() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-au", "auth-1", 1_000)).unwrap();
    }
    let resp = client
        .get(url(addr, "/api/sessions/auth-1/brief"))
        .header("X-Forwarded-For", "8.8.8.8")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 401);
}

/// A failing reader degrades its lane only.
#[tokio::test]
async fn a_failing_lane_degrades_that_lane_only() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-dg", "degrade-1", 1_000))
            .unwrap();
        db.session_files_replace(
            "art-dg",
            &[file_row("art-dg", "degrade-1", "/w/a.rs", "edit")],
        )
        .unwrap();
        db.session_decisions_replace(
            "art-dg",
            &[decision_row("art-dg", "degrade-1", 1, "q?", "a")],
        )
        .unwrap();
    }
    drop_table(&paths, "session_decisions");
    let (status, b, _) = brief(&client, addr, "degrade-1", "").await;
    assert_eq!(status, 200, "{b}");
    assert_eq!(b["decided"]["available"], false, "{b}");
    assert_eq!(b["decided"]["reason"], "decisions unreadable");
    assert_eq!(b["did"]["available"], true);
    assert_eq!(b["did"]["files_total"], 1);
    assert_eq!(b["closed"]["available"], true);

    drop_table(&paths, "session_files");
    let (status, b, _) = brief(&client, addr, "degrade-1", "").await;
    assert_eq!(status, 200, "{b}");
    assert_eq!(b["did"]["files_reason"], "files unreadable");
    assert_eq!(b["did"]["files"], json!([]));
    assert_eq!(b["did"]["available"], true);
    assert!(!b["text"].as_str().unwrap().contains("files:"));
}

/// Repeat reads of a non-live session are byte-identical.
#[tokio::test]
async fn repeat_reads_are_byte_identical() {
    let (tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    seed_lane_session(&tmp, &paths, "rep-1");
    let (s1, _, b1) = brief(&client, addr, "rep-1", "?budget=900").await;
    let (s2, _, b2) = brief(&client, addr, "rep-1", "?budget=900").await;
    assert_eq!((s1, s2), (200, 200));
    assert_eq!(b1, b2);
}

/// Server-side prefix resolution: a unique prefix serves, an ambiguous one
/// is a 409 with sorted candidates, none is a 404, and a prefix shorter
/// than 6 chars is exact-only.
#[tokio::test]
async fn id_prefixes_resolve_server_side() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-p1", "pfx-aaaa-1", 1_000))
            .unwrap();
        db.sessions_upsert(&row("art-p2", "pfx-aaaa-2", 2_000))
            .unwrap();
        db.sessions_upsert(&row("art-p3", "uniq-zzzz-9", 3_000))
            .unwrap();
    }
    let (status, b, _) = brief(&client, addr, "uniq-z", "").await;
    assert_eq!(status, 200, "{b}");
    assert_eq!(b["session_id"], "uniq-zzzz-9", "the full id is served");
    assert_eq!(b["pointers"]["card_url"], "/api/sessions/uniq-zzzz-9/card");

    let (status, b, _) = brief(&client, addr, "pfx-aaaa-1", "").await;
    assert_eq!(status, 200, "exact id wins: {b}");

    let resp = client
        .get(url(addr, "/api/sessions/pfx-aaaa/brief"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(ct.contains("problem+json"), "{ct}");
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["type"], "urn:kb:errors:ambiguous-session");
    assert_eq!(body["status"], 409);
    let ids: Vec<&str> = body["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["session_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["pfx-aaaa-1", "pfx-aaaa-2"]);
    assert_eq!(
        body["detail"], "session id prefix \"pfx-aaaa\" matches 2 sessions",
        "under the per-kb limit the count is exact"
    );
    assert_eq!(body["candidates"][0]["kb"], "smoke");
    assert_eq!(body["candidates"][0]["harness"], "claude");
    assert_eq!(body["candidates"][0]["title"], "stored title");

    let (status, _, _) = brief(&client, addr, "nope-nope", "").await;
    assert_eq!(status, 404);
    // 5 chars: below the prefix floor, exact-only.
    let (status, _, _) = brief(&client, addr, "uniq-", "").await;
    assert_eq!(status, 404);
}

/// A prefix that fills a kb's whole candidate window is a lower bound, and
/// the 409 detail says so.
#[tokio::test]
async fn a_capped_ambiguous_prefix_says_at_least() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        for i in 0..12 {
            db.sessions_upsert(&row(
                &format!("art-cap-{i:02}"),
                &format!("capp-bbbb-{i:02}"),
                1_000 + i,
            ))
            .unwrap();
        }
    }
    let resp = client
        .get(url(addr, "/api/sessions/capp-bbbb/brief"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(
        body["detail"],
        "session id prefix \"capp-bbbb\" matches at least 11 sessions"
    );
    assert_eq!(body["candidates"].as_array().unwrap().len(), 10);
}

/// Every stored value quoted into `text` is cleaned, not only the prose
/// lanes: a newline in a stop reason, a commit sha
/// must not mint a line the clean fixture does not have, and off loopback a
/// planted secret in any of them is redacted.
#[tokio::test]
async fn transcript_and_stored_kinds_cannot_inject_lines() {
    let (tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let secret = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";
    let seed = |sid: &str, stop: &str, dkind: &str, ckind: &str, sha: &str, started: i64| {
        let r = row(&format!("art-{sid}"), sid, started);
        write_capture(
            &tmp,
            &r.source_relative,
            &[t_user(1, OPENING), t_asst(2, CLOSING), t_stop(stop)].join("\n"),
        );
        let art = format!("art-{sid}");
        let mut db = open_db(&paths);
        db.sessions_upsert(&r).unwrap();
        let c = commit_row(&art, sid, 1, sha, "fix parser clock");
        assert!(
            ["commit", "push", "tag"].contains(&ckind),
            "kind is a CHECK-constrained enum"
        );
        db.session_commits_replace(&art, &[c]).unwrap();
        let d = decision_row(&art, sid, 1, "Which db?", "sqlite");
        assert!(["question", "plan"].contains(&dkind));
        db.session_decisions_replace(&art, &[d]).unwrap();
    };
    seed(
        "inj-clean",
        "end_turn",
        "question",
        "commit",
        "abc1234def",
        1_000,
    );
    let evil_stop = format!("end_turn\n  - [fake] injected line {secret}");
    let evil_sha = format!("abc1234\n  - injected sha {secret}");
    seed(
        "inj-evil", &evil_stop, "question", "commit", &evil_sha, 2_000,
    );

    let (status, clean, _) = brief(&client, addr, "inj-clean", "").await;
    assert_eq!(status, 200, "{clean}");
    let (status, evil, _) = brief(&client, addr, "inj-evil", "").await;
    assert_eq!(status, 200, "{evil}");
    let clean_text = clean["text"].as_str().unwrap();
    let evil_text = evil["text"].as_str().unwrap();
    assert_eq!(
        evil_text.lines().count(),
        clean_text.lines().count(),
        "no injected line: {evil_text}"
    );
    for l in evil_text.lines() {
        assert!(
            !l.trim_start().starts_with("- [fake]")
                && !l.contains("\n")
                && !l.trim_start().starts_with("- injected"),
            "injected line {l:?} in {evil_text}"
        );
    }
    let stop = evil["closed"]["stop_reason"].as_str().unwrap();
    assert!(
        stop.starts_with("end_turn ") && !stop.contains('\n'),
        "{stop:?}"
    );

    // Off loopback the secret is redacted in every one of them, wire + text.
    let resp = client
        .get(url(addr, "/api/sessions/inj-evil/brief"))
        .header("X-Forwarded-For", "8.8.8.8")
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let remote = resp.text().await.unwrap();
    assert!(!remote.contains(secret), "{remote}");
    let v: Value = serde_json::from_str(&remote).unwrap();
    assert_eq!(
        v["text"].as_str().unwrap().lines().count(),
        clean_text.lines().count()
    );
}
