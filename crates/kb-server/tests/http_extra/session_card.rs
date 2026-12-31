//! A3 card HTTP tests: tests 2, 3, 4, 5, 6, 7, 9, 10 (HTTP half) and 11's
//! card/live-status halves, over the in-process daemon (the `slates.rs`
//! boot shape) with SYNTHETIC session rows seeded straight into the kb's
//! `index.db` via `kb_core::storage::sqlite::Db` — the exact write surface
//! the enrichment hook uses (`sessions_upsert` + the `*_replace` fns), so
//! `is_newest` maintenance runs just as in production.
//!
//! What these are FOR: the wire contract of `GET
//! /api/sessions/{sid}/card`, `GET /api/sessions/{sid}/children` and the
//! `tree=` list param — newest-capture scoping, byte-identical repeat
//! reads, per-lane drop-on-error, no transcript body, 120-child paging,
//! single-slate reads, tree default/cursor/child_count over HTTP, and the
//! mid-tree child_count consistency between list and card (the one
//! card-predicate definition). The pure half of each behaviour is pinned
//! by `kb_core`'s own unit tests; nothing here re-asserts storage
//! arithmetic.
use crate::common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ServerSection, TerminalSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::storage::sqlite::{
    Db, MemoryRecallRow, SessionCommitRow, SessionDecisionRow, SessionFileRow, SessionResearchRow,
    SessionRow,
};
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const FIXTURE_TOKEN: &str = "test-token-session-card-fixture";

pub(crate) async fn boot() -> (tempfile::TempDir, std::net::SocketAddr, KbPaths) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();

    let daemon_name = format!(
        "test-session-card-{}",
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

pub(crate) fn url(addr: std::net::SocketAddr, path: &str) -> String {
    format!("http://{addr}{path}")
}

pub(crate) async fn get_json(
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
        message_count: 42,
        first_user_prompt: Some("synthetic prompt".into()),
        source_relative: format!("sessions/session-{started_at}-{sid}.html"),
        title: Some("synthetic title".into()),
        cwd: Some("/work/alpha".into()),
        git_branch: Some("main".into()),
        files_read_count: 3,
        files_edited_count: 2,
        token_total: 12_345,
        tool_calls: 9,
        model: Some("synthetic-model".into()),
        error_count: 1,
        subagent_count: 1,
        subagent_tokens: 5_000,
        subagent_tool_calls: 4,
        subagent_files_edited: 1,
        subagent_launched_unstatted: 0,
        project_key: Some("-work-alpha".into()),
        repo_root: Some("/work/alpha".into()),
        harness: "claude".into(),
        cc_version: None,
        last_assistant_text: Some("synthetic closing prose".into()),
        all_cwds: None,
        commit_count: 0,
        user_turns: 2,
        active_secs: 321,
        substance: None,
        segment_of: None,
        segment_idx: None,
        evidence_json: None,
        parent_session_id: None,
        root_session_id: None,
        project_slug: None,
        continued_from_harness: None,
        continued_from_session_id: None,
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

fn open_db(paths: &KbPaths) -> Db {
    Db::open(&paths.kb_sqlite(&KbName::new("smoke").unwrap())).unwrap()
}

fn seed_file(db: &mut Db, artifact_id: &str, sid: &str, n: usize) {
    let files: Vec<SessionFileRow> = (0..n)
        .map(|i| file_row(artifact_id, sid, &format!("/work/f{i}.rs"), "edit"))
        .collect();
    db.session_files_replace(artifact_id, &files).unwrap();
}

/// Test 2 — the card is scoped to the NEWEST capture: an older capture's 1
/// file must not leak in beside the newer capture's 3.
#[tokio::test]
async fn card_is_scoped_to_the_newest_capture() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-old", "cap-1", 1_000)).unwrap();
        db.sessions_upsert(&row("art-new", "cap-1", 2_000)).unwrap();
        seed_file(&mut db, "art-old", "cap-1", 1);
        seed_file(&mut db, "art-new", "cap-1", 3);
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/cap-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["schema"], "kb-session-card/1");
    assert_eq!(card["artifact_id"], "art-new");
    assert_eq!(card["files"]["total"], 3, "only the newest capture's files");
    assert_eq!(card["files"]["files"].as_array().unwrap().len(), 3);
}

/// Test 3 — repeat reads of a non-live session are byte-identical.
#[tokio::test]
async fn card_repeat_reads_are_byte_identical_for_a_non_live_session() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        let mut r = row("art-1", "rep-1", 1_000);
        r.project_slug = Some("alpha".into());
        db.sessions_upsert(&r).unwrap();
        seed_file(&mut db, "art-1", "rep-1", 2);
    }
    let (s1, _, b1) = get_json(&client, addr, "/api/sessions/rep-1/card").await;
    let (s2, _, b2) = get_json(&client, addr, "/api/sessions/rep-1/card").await;
    assert_eq!((s1, s2), (200, 200));
    assert_eq!(b1, b2, "two card reads must be byte-identical");
    // The terminal lane is registry-derived in both reads (disabled here).
    assert!(b1.contains(
        r#""terminal":{"available":false,"reason":"terminal disabled","admitted":false}"#
    ));
}

/// Test 4 — a failing lane degrades that lane only: an invalid
/// `project_slug` yields `slate.available == false` with a reason, 200,
/// and every sibling lane intact (including `outcome`, whose verdict
/// comes from the loaded row, not the slate reader).
#[tokio::test]
async fn a_failing_lane_degrades_that_lane_only() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        let mut r = row("art-1", "bad-1", 1_000);
        r.project_slug = Some("Bad Slug!".into());
        db.sessions_upsert(&r).unwrap();
        seed_file(&mut db, "art-1", "bad-1", 1);
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/bad-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["slate"]["available"], false);
    assert_eq!(card["slate"]["reason"], "no project slug");
    assert_eq!(card["summary"]["available"], true);
    assert_eq!(card["outcome"]["available"], true);
    assert_eq!(card["files"]["available"], true);
    assert_eq!(card["files"]["total"], 1);
}

/// Test 5 — the card carries no transcript body: the sentinel seeded as the
/// capped outcome preview rides the wire exactly twice — structured
/// (`outcome.last_assistant_text`) and rendered (`text`) — and never as a
/// raw turn; no transcript-bearing keys ride along.
#[tokio::test]
async fn card_carries_no_transcript_body() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    const SENTINEL: &str = "TRANSCRIPT-BODY-SENTINEL-7f3a";
    {
        let mut db = open_db(&paths);
        let mut r = row("art-1", "sent-1", 1_000);
        r.last_assistant_text = Some(SENTINEL.to_string());
        db.sessions_upsert(&r).unwrap();
    }
    let (status, card, body) = get_json(&client, addr, "/api/sessions/sent-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["outcome"]["last_assistant_text"], SENTINEL);
    assert!(
        card["text"].as_str().unwrap_or_default().contains(SENTINEL),
        "rendered text carries the capped preview"
    );
    assert_eq!(
        body.matches(SENTINEL).count(),
        2,
        "the preview appears only as outcome.last_assistant_text + rendered text — no raw turn body rides along"
    );
    // No transcript-bearing keys anywhere on the card.
    for forbidden in ["turns", "transcript", "body_text", "jsonl"] {
        assert!(
            !body.contains(&format!("\"{forbidden}\"")),
            "card must not carry a `{forbidden}` lane: {body}"
        );
    }
}

/// Test 6 — a parent's `files` keeps its own rows; the children's file
/// counts are never summed into it.
#[tokio::test]
async fn parent_files_are_not_summed_with_children() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-root", "tree-R", 1_000))
            .unwrap();
        let mut child = row("art-c1", "tree-C1", 1_100);
        child.root_session_id = Some("tree-R".into());
        child.parent_session_id = Some("tree-R".into());
        child.files_edited_count = 40;
        db.sessions_upsert(&child).unwrap();
        seed_file(&mut db, "art-root", "tree-R", 1);
        seed_file(&mut db, "art-c1", "tree-C1", 2);
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/tree-R/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(
        card["files"]["total"], 1,
        "the parent keeps its own row only"
    );
    assert_eq!(card["children"]["total"], 1);
    let item = &card["children"]["items"][0];
    assert_eq!(item["session_id"], "tree-C1");
    assert_eq!(
        item["files_edited_count"], 40,
        "children show their own counts, never folded into the parent"
    );
}

/// NOWSUB — each child row carries its own `error_count` (0 included), on
/// the card and on `/children`; the parent's figures are not touched.
#[tokio::test]
async fn child_rows_carry_their_own_error_count() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-root", "err-R", 1_000))
            .unwrap();
        for (i, errs) in [(1_i64, 2_u32), (2, 0)] {
            let mut c = row(&format!("art-e{i}"), &format!("err-C{i}"), 1_000 + i);
            c.root_session_id = Some("err-R".into());
            c.parent_session_id = Some("err-R".into());
            c.error_count = errs;
            db.sessions_upsert(&c).unwrap();
        }
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/err-R/card").await;
    assert_eq!(status, 200, "{card}");
    let items = &card["children"]["items"];
    assert_eq!(items[0]["session_id"], "err-C1");
    assert_eq!(items[0]["error_count"], 2);
    assert_eq!(items[1]["error_count"], 0);
    assert_eq!(card["children"]["total"], 2);
    let (status, kids, _) = get_json(&client, addr, "/api/sessions/err-R/children").await;
    assert_eq!(status, 200, "{kids}");
    assert_eq!(kids["items"][0]["error_count"], 2);
    assert_eq!(kids["items"][1]["error_count"], 0);
}

/// Test 7 — 120 children + 2 grandchildren (the root's flood is 122
/// rows) page 50/50/22 with no gaps/dups, `next_after` null on the
/// last page, a colon-bearing id round-trips through the cursor, a
/// malformed cursor 400s, and a non-root uses the parent predicate.
#[tokio::test]
async fn children_are_paged_by_started_at_then_session_id_without_gaps_or_dups() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-root", "page-root", 500))
            .unwrap();
        for i in 0..120 {
            // One id carries a colon so the cursor grammar is exercised
            // exactly as the brief pins it.
            let sid = if i == 57 {
                "page-child:with:colons".to_string()
            } else {
                format!("page-child-{i:03}")
            };
            let mut c = row(&format!("art-c{i}"), &sid, 1_000 + i as i64);
            c.root_session_id = Some("page-root".into());
            c.parent_session_id = Some("page-root".into());
            db.sessions_upsert(&c).unwrap();
        }
        // Two grandchildren under the first child (the non-root case).
        for j in 0..2 {
            let mut g = row(&format!("art-g{j}"), &format!("page-gc-{j}"), 5_000 + j);
            g.root_session_id = Some("page-root".into());
            g.parent_session_id = Some("page-child-000".into());
            db.sessions_upsert(&g).unwrap();
        }
    }
    let mut seen: Vec<String> = Vec::new();
    let mut after: Option<String> = None;
    for page in 0..3 {
        let path = match &after {
            Some(a) => format!("/api/sessions/page-root/children?limit=50&after={a}"),
            None => "/api/sessions/page-root/children?limit=50".to_string(),
        };
        let (status, v, _) = get_json(&client, addr, &path).await;
        assert_eq!(status, 200, "page {page}: {v}");
        assert_eq!(v["total"], 122, "the root's flood includes grandchildren");
        let items = v["items"].as_array().unwrap();
        assert_eq!(
            items.len(),
            if page < 2 { 50 } else { 22 },
            "page {page} size"
        );
        for it in items {
            seen.push(it["session_id"].as_str().unwrap().to_string());
        }
        after = v["next_after"].as_str().map(str::to_string);
        if page < 2 {
            assert!(after.is_some(), "page {page} must continue");
        }
    }
    assert_eq!(after, None, "next_after is null on the last page");
    let mut dedup = seen.clone();
    dedup.sort();
    dedup.dedup();
    assert_eq!(seen.len(), 122, "no gaps, no dups across 50/50/22");
    assert_eq!(dedup.len(), 122);
    assert!(
        seen.contains(&"page-child:with:colons".to_string()),
        "{seen:?}"
    );

    // Malformed cursor → 400.
    let (status, v, _) =
        get_json(&client, addr, "/api/sessions/page-root/children?after=nope").await;
    assert_eq!(status, 400, "{v}");

    // The card's children total agrees with /children's total.
    let (status, card, _) = get_json(&client, addr, "/api/sessions/page-root/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["children"]["total"], 122);
    assert_eq!(card["summary"]["child_total"], 122);

    // A non-root page uses the parent predicate (direct children only).
    let (status, v, _) = get_json(&client, addr, "/api/sessions/page-child-000/children").await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["total"], 2);
    let ids: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["session_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["page-gc-0", "page-gc-1"]);
}

/// Test 9 — the slate lane reads exactly one slate (this session's
/// project slug) and only this session's posts (`prov.session_id` and
/// `session:<sid>` refs); a NULL slug yields the reason while another
/// slate exists.
#[tokio::test]
async fn slate_lane_reads_exactly_one_slate_and_only_this_sessions_posts() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        let mut r = row("art-1", "slate-1", 1_000);
        r.project_slug = Some("alpha".into());
        db.sessions_upsert(&r).unwrap();
        let mut n = row("art-2", "noslug-1", 1_000);
        n.project_slug = None;
        db.sessions_upsert(&n).unwrap();
    }
    // One slate for this session, one for another; posts from a third
    // session and an unrelated ref must not leak in.
    let post = |slug: &str, line: &str, sid: &str, refs: Value| {
        let client = client.clone();
        let slug = slug.to_string();
        let line = line.to_string();
        let sid = sid.to_string();
        async move {
            let mut b = json!({
                "kind": "found",
                "line": line,
                "prov": {"harness": "claude", "session_id": sid, "cwd": "/work"},
            });
            b["refs"] = refs;
            let resp = client
                .post(url(addr, &format!("/api/slates/{slug}/posts")))
                .json(&b)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), 201, "post {line} into {slug}");
        }
    };
    post(
        "alpha",
        "mine via prov",
        "slate-1",
        json!(["path:synthetic/alpha.txt"]),
    )
    .await;
    post(
        "alpha",
        "mine via ref",
        "other-sess",
        json!(["session:slate-1"]),
    )
    .await;
    post(
        "alpha",
        "someone else's",
        "other-sess",
        json!(["path:synthetic/beta.txt"]),
    )
    .await;
    post(
        "beta",
        "wrong slate entirely",
        "slate-1",
        json!(["session:slate-1"]),
    )
    .await;

    let (status, card, _) = get_json(&client, addr, "/api/sessions/slate-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["slate"]["available"], true);
    assert_eq!(card["slate"]["slug"], "alpha");
    assert_eq!(card["slate"]["total"], 2);
    let lines: Vec<&str> = card["slate"]["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["line"].as_str().unwrap())
        .collect();
    assert_eq!(
        lines,
        vec!["mine via ref", "mine via prov"],
        "20 newest, seq desc"
    );

    let (status, card, _) = get_json(&client, addr, "/api/sessions/noslug-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["slate"]["available"], false);
    assert_eq!(card["slate"]["reason"], "no project slug");
}

/// Test 10 (HTTP half) — `tree=` grammar is closed, collapsed is the
/// default, `child_count` rides the list, and the keyset cursor stays
/// coherent across a page boundary with hidden children interleaved.
#[tokio::test]
async fn tree_param_over_http_hides_children_and_cursor_stays_coherent() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        // Roots and children interleaved in started_at so a collapsed
        // walk must skip children mid-page without dropping a root.
        db.sessions_upsert(&row("art-r1", "tree-r1", 1_000))
            .unwrap();
        let mut c1 = row("art-c1", "tree-c1", 1_100);
        c1.root_session_id = Some("tree-r1".into());
        c1.parent_session_id = Some("tree-r1".into());
        db.sessions_upsert(&c1).unwrap();
        db.sessions_upsert(&row("art-r2", "tree-r2", 1_200))
            .unwrap();
        let mut c2 = row("art-c2", "tree-c2", 1_300);
        c2.root_session_id = Some("tree-r1".into());
        c2.parent_session_id = Some("tree-r1".into());
        db.sessions_upsert(&c2).unwrap();
        db.sessions_upsert(&row("art-r3", "tree-r3", 1_400))
            .unwrap();
        // A mid-tree node with children of its own: list and card must
        // agree on its child count (the ONE card-predicate definition).
        let mut mid = row("art-mid", "tree-mid", 1_050);
        mid.root_session_id = Some("tree-r1".into());
        mid.parent_session_id = Some("tree-r1".into());
        db.sessions_upsert(&mid).unwrap();
        for j in 0..2 {
            let mut g = row(&format!("art-g{j}"), &format!("tree-g{j}"), 1_060 + j);
            g.root_session_id = Some("tree-r1".into());
            g.parent_session_id = Some("tree-mid".into());
            db.sessions_upsert(&g).unwrap();
        }
    }
    // Closed grammar: anything but collapsed|flat 400s.
    let (status, v, _) = get_json(&client, addr, "/api/sessions?tree=weird").await;
    assert_eq!(status, 400, "{v}");

    // Default = collapsed: 4 roots (mid is rooted, so hidden too).
    let (status, v, _) = get_json(&client, addr, "/api/sessions?limit=100").await;
    assert_eq!(status, 200, "{v}");
    let ids: Vec<&str> = v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["session_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["tree-r3", "tree-r2", "tree-r1"], "{ids:?}");

    // Flat shows every newest row.
    let (status, v, _) = get_json(&client, addr, "/api/sessions?limit=100&tree=flat").await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["sessions"].as_array().unwrap().len(), 8);

    // child_count on the root = its whole flood; on the mid node = its
    // direct children — the same numbers its card reports.
    let (status, v, _) = get_json(&client, addr, "/api/sessions?limit=100&tree=flat").await;
    assert_eq!(status, 200, "{v}");
    let counts: BTreeMap<&str, u64> = v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["session_id"].as_str().unwrap(),
                s["child_count"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(counts["tree-r1"], 5, "c1, c2, mid, g0, g1");
    assert_eq!(counts["tree-mid"], 2, "g0, g1");
    assert_eq!(counts["tree-r2"], 0);

    let (status, card, _) = get_json(&client, addr, "/api/sessions/tree-mid/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["summary"]["child_total"], 2);
    assert_eq!(card["children"]["total"], 2);

    // Keyset coherence: limit=1 walk over the collapsed default yields
    // each root exactly once, in order, no gap despite interleaved
    // hidden children.
    let mut walked: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let path = match &cursor {
            Some(c) => format!("/api/sessions?limit=1&cursor={c}"),
            None => "/api/sessions?limit=1".to_string(),
        };
        let (status, v, _) = get_json(&client, addr, &path).await;
        assert_eq!(status, 200, "{v}");
        let rows = v["sessions"].as_array().unwrap();
        if rows.is_empty() {
            break;
        }
        walked.push(rows[0]["session_id"].as_str().unwrap().to_string());
        cursor = v["next_cursor"].as_i64().map(|n| n.to_string());
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        walked,
        vec![
            "tree-r3".to_string(),
            "tree-r2".to_string(),
            "tree-r1".to_string()
        ],
        "coherent keyset walk over the collapsed set"
    );
}

/// Test 11 (card + wire halves) — an omp child's card resumes the ROOT,
/// a live registry row for the child resolves to the root over
/// live-status, and the card's `summary.resume` equals the detail
/// route's `resume`.
#[tokio::test]
async fn resume_targets_the_root_for_omp_children_over_http() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        let mut root = row("art-root", "tree-root", 1_000);
        root.harness = "omp".into();
        db.sessions_upsert(&root).unwrap();
        let mut child = row("art-child", "child-1", 1_100);
        child.harness = "omp".into();
        child.root_session_id = Some("tree-root".into());
        child.parent_session_id = Some("tree-root".into());
        db.sessions_upsert(&child).unwrap();
    }
    let (status, detail, _) = get_json(&client, addr, "/api/sessions/child-1").await;
    assert_eq!(status, 200, "{detail}");
    assert_eq!(detail["resume"], "omp -r tree-root");

    let (status, card, _) = get_json(&client, addr, "/api/sessions/child-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["summary"]["resume"], "omp -r tree-root");
    assert_eq!(card["summary"]["resume"], detail["resume"]);

    // The child's card is live-lane silent until it beats.
    assert_eq!(card["live"]["available"], false);
    let resp = client
        .post(url(addr, "/api/sessions/beat"))
        .json(&json!({
            "session_id": "child-1",
            "harness": "omp",
            "event": "start",
            "at": chrono::Utc::now().to_rfc3339(),
            "cwd": "/work/alpha",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "beat for child-1");

    let (status, live, _) = get_json(&client, addr, "/api/sessions/live-status").await;
    assert_eq!(status, 200, "{live}");
    let rows = live["sessions"].as_array().unwrap();
    let reg = rows
        .iter()
        .find(|r| r["session_id"] == "child-1")
        .expect("registry row for child-1 in live-status");
    assert_eq!(
        reg["resume"], "omp -r tree-root",
        "a registry row resolves its resume to the root via sessions_root_of"
    );

    // The card's live lane now names the same session with the reduced
    // field set (no last_tool/background/last_line/cwd).
    let (status, card, _) = get_json(&client, addr, "/api/sessions/child-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["live"]["available"], true);
    for forbidden in ["last_tool", "background", "last_line", "cwd"] {
        assert!(
            card["live"].get(forbidden).is_none(),
            "live lane carries no `{forbidden}` (scrub grammar stays in live-status)"
        );
    }
    assert!(card["live"].get("save").is_none(), "{card}");

    // A session whose own file fell behind says so on its live row and its
    // card, and stops saying it once the file is up to date again.
    for (save, want) in [
        (
            json!({"state": "behind", "since": 1_800_000_000, "copy": true}),
            true,
        ),
        (json!({"state": "saved"}), false),
    ] {
        let resp = client
            .post(url(addr, "/api/sessions/beat"))
            .json(&json!({
                "v": 1,
                "session_id": "child-1",
                "harness": "omp",
                "event": "status",
                "at": chrono::Utc::now().to_rfc3339(),
                "status": {"save": save},
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "status beat for child-1");
        let (_, live, _) = get_json(&client, addr, "/api/sessions/live-status").await;
        let reg = live["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["session_id"] == "child-1")
            .expect("registry row for child-1")
            .clone();
        assert_eq!(reg["status"]["save"]["state"], save["state"], "{reg}");
        let (_, card, _) = get_json(&client, addr, "/api/sessions/child-1/card").await;
        assert_eq!(card["live"].get("save").is_some(), want, "{card}");
    }
}

/// Research/decisions lanes ride the card (happy path): counts and first
/// items. Pinned indirectly by test 3's byte-identical reads, but the
/// lane shapes themselves are asserted here so a reader regression fails
/// loudly instead of silently degrading.
#[tokio::test]
async fn research_and_decisions_lanes_ride_the_card() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-1", "lane-1", 1_000)).unwrap();
        db.session_research_replace(
            "art-1",
            &[
                SessionResearchRow {
                    artifact_id_session: "art-1".into(),
                    session_id: "lane-1".into(),
                    seq: 1,
                    kind: "web".into(),
                    query: "synthetic query".into(),
                },
                SessionResearchRow {
                    artifact_id_session: "art-1".into(),
                    session_id: "lane-1".into(),
                    seq: 2,
                    kind: "kb_search".into(),
                    query: "another query".into(),
                },
            ],
        )
        .unwrap();
        db.session_decisions_replace(
            "art-1",
            &[SessionDecisionRow {
                artifact_id_session: "art-1".into(),
                session_id: "lane-1".into(),
                seq: 1,
                kind: "plan".into(),
                prompt: "synthetic prompt".into(),
                answer: Some("synthetic answer".into()),
            }],
        )
        .unwrap();
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/lane-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["research"]["total"], 2);
    assert_eq!(card["research"]["kind_counts"]["web"], 1);
    assert_eq!(card["research"]["items"][0]["query"], "synthetic query");
    assert_eq!(card["decisions"]["total"], 1);
    assert_eq!(card["decisions"]["decisions"][0]["kind"], "plan");
    // Unknown session → 404 on both routes.
    let (status, _, _) = get_json(&client, addr, "/api/sessions/nope/card").await;
    assert_eq!(status, 404);
    let (status, _, _) = get_json(&client, addr, "/api/sessions/nope/children").await;
    assert_eq!(status, 404);
}

// ===== T13: the registry-derived terminal lane ===============================

/// The fake runner: a `UnixListener` in the test tempdir answering
/// scripted `list`/`enter` replies, with a connection counter.
struct FakeRunner {
    conns: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    socket: std::path::PathBuf,
}

fn spawn_fake_runner(
    dir: &std::path::Path,
    replies: std::collections::HashMap<String, String>,
) -> FakeRunner {
    use std::sync::atomic::Ordering;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let sock = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let conns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = conns.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => return,
            };
            counter.fetch_add(1, Ordering::SeqCst);
            let replies = replies.clone();
            tokio::spawn(async move {
                let mut line = String::new();
                let mut reader = tokio::io::BufReader::new(stream);
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let op = serde_json::from_str::<serde_json::Value>(line.trim())
                    .ok()
                    .and_then(|v| v.get("op").and_then(|v| v.as_str()).map(String::from))
                    .unwrap_or_default();
                let reply = replies.get(&op).cloned().unwrap_or_else(|| {
                    "{\"status\":\"err\",\"code\":\"not_found\",\"message\":\"no script\"}"
                        .to_string()
                });
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    FakeRunner {
        conns,
        socket: sock,
    }
}

fn runner_list_reply(ids: &[&str]) -> String {
    let items: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({
                "id": id,
                "harness": "omp",
                "cwd": "/work/proj",
                "started_unix": 1234567890,
                "resume_sid": null,
                "pane_pid": 4242,
                "cols": 120,
                "rows": 40,
                "bracket_paste_flag": true,
                "pane_dead": false,
                "exit_code": null,
                "grid_owner": null,
            })
        })
        .collect();
    json!({"status":"ok","data":items}).to_string()
}

fn origin_header(addr: std::net::SocketAddr) -> String {
    format!("http://{addr}")
}

async fn boot_terminal(
    runner_socket: std::path::PathBuf,
) -> (tempfile::TempDir, std::net::SocketAddr, KbPaths) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    let daemon_name = format!(
        "test-session-card-term-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(
        KbName::new("smoke").unwrap(),
        KbSection {
            path: source,
            reconcile_secs: None,
            skip_patterns: Vec::new(),
            ui: UiSection::default(),
            embedding_model: None,
            reranker_model: None,
            chunked_embeddings: false,
            graph_boost: None,
            outbound: None,
            atlas: None,
            templates: std::collections::BTreeMap::new(),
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
        terminal: TerminalSection {
            enabled: Some(true),
            runner_socket: Some(runner_socket),
            ticket_ttl_secs: None,
            refuse_token_callers: None,
            runner_timeout_secs: None,
            files: None,
            max_terms: None,
            exec: None,
            browser: None,
            pause: None,
            move_in: None,
        },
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

/// A child whose root is bound to a kb-term terminal resolves the card's
/// `terminal` lane to that root's terminal with `via: "root"`; the root
/// itself carries no `via`.
#[tokio::test]
async fn card_terminal_lane_for_a_child_resolves_to_the_root_terminal() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), runner_list_reply(&["abc123"]));
    let fake_dir = tempfile::tempdir().unwrap();
    let fake = spawn_fake_runner(fake_dir.path(), replies);
    let (_tmp, addr, paths) = boot_terminal(fake.socket.clone()).await;
    let client = reqwest::Client::new();
    // Deterministic directory refresh: the list reply populates it.
    let resp = client
        .get(url(addr, "/api/terms"))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status().as_u16(),
        200,
        "terms list: {:?}",
        resp.text().await
    );
    {
        let mut db = open_db(&paths);
        let mut root = row("art-root", "tree-root", 1_000);
        root.harness = "omp".into();
        db.sessions_upsert(&root).unwrap();
        let mut child = row("art-child", "child-1", 1_100);
        child.harness = "omp".into();
        child.root_session_id = Some("tree-root".into());
        child.parent_session_id = Some("tree-root".into());
        db.sessions_upsert(&child).unwrap();
    }
    let resp = client
        .post(url(addr, "/api/sessions/beat"))
        .json(&json!({
            "v": 1,
            "session_id": "tree-root",
            "harness": "omp",
            "event": "start",
            "at": chrono::Utc::now().to_rfc3339(),
            "term": "abc123",
            "pid": 4242,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status().as_u16(),
        200,
        "root beat: {:?}",
        resp.text().await
    );
    let (status, card, _) = get_json(&client, addr, "/api/sessions/child-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["terminal"]["available"], true, "{card}");
    assert_eq!(card["terminal"]["term_id"], "abc123", "{card}");
    assert_eq!(card["terminal"]["harness"], "omp", "{card}");
    assert_eq!(card["terminal"]["state"], "working", "{card}");
    assert_eq!(card["terminal"]["blocked"], false, "{card}");
    assert_eq!(card["terminal"]["admitted"], true, "{card}");
    assert_eq!(card["terminal"]["via"], "root", "{card}");
    assert!(card["terminal"].get("reason").is_none(), "{card}");
    let (status, card, _) = get_json(&client, addr, "/api/sessions/tree-root/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["terminal"]["available"], true, "{card}");
    assert_eq!(card["terminal"]["term_id"], "abc123", "{card}");
    assert!(card["terminal"].get("via").is_none(), "{card}");
    assert!(
        fake.conns.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "the directory refresh must have dialed the runner"
    );
}

// ===== FXA3 post-merge fix-ups ===============================================

/// A two-kb boot (the `boot` shape, one extra empty corpus) — the
/// cross-kb fan-out proofs need a second kb whose storage can be broken
/// independently of `smoke`.
pub(crate) async fn boot_two_kbs() -> (tempfile::TempDir, std::net::SocketAddr, KbPaths) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    let source2 = tmp.path().join("corpus2");
    std::fs::create_dir_all(&source2).unwrap();
    let daemon_name = format!(
        "test-session-card-2kb-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let section = |path: std::path::PathBuf| KbSection {
        path,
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
    };
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), section(source));
    kb_map.insert(KbName::new("other").unwrap(), section(source2));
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
    let paths = KbPaths::rooted_at(tmp.path(), &daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr, paths)
}

fn open_kb_db(paths: &KbPaths, kb: &str) -> Db {
    Db::open(&paths.kb_sqlite(&KbName::new(kb).unwrap())).unwrap()
}

/// Drop one of a kb's sqlite tables under the running daemon: a genuine
/// storage failure, so the lanes must degrade (available:false +
/// reason + warn, never 500 and never invented data).
fn drop_table(paths: &KbPaths, kb: &str, table: &str) {
    let path = paths.kb_sqlite(&KbName::new(kb).unwrap());
    let conn = rusqlite::Connection::open(&path).expect("raw open");
    conn.execute_batch(&format!("DROP TABLE {table}"))
        .expect("drop table");
}

/// The `files` lane's action buckets: one read, one edit, one write.
/// Swapping the buckets would keep `total` green without this pin.
#[tokio::test]
async fn files_lane_counts_read_edit_write_buckets() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-buckets", "buckets-1", 1_000))
            .unwrap();
        db.session_files_replace(
            "art-buckets",
            &[
                file_row("art-buckets", "buckets-1", "/work/alpha/a-read.rs", "read"),
                file_row("art-buckets", "buckets-1", "/work/alpha/b-edit.rs", "edit"),
                file_row(
                    "art-buckets",
                    "buckets-1",
                    "/work/alpha/c-write.rs",
                    "write",
                ),
            ],
        )
        .unwrap();
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/buckets-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["files"]["total"], 3);
    assert_eq!(card["files"]["read"], 1);
    assert_eq!(card["files"]["edited"], 1);
    assert_eq!(card["files"]["wrote"], 1);
}

/// `not_committed` end-to-end: 25 resolved commits against a real git
/// repo, the session touched the OLDEST commit's file (outside the
/// newest-20 window, so excluded from the touched set) and two files of the
/// NEWEST commit (inside the window, so covered), one of them the last of
/// forty. Dropping the `reverse()` or the 20-cap would change this pin.
#[tokio::test]
async fn not_committed_window_caps_at_newest_twenty_with_caption() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    // A real git repo with 25 commits, one distinct file each.
    let repo_dir = _tmp.path().join("gitrepo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo_dir)
            .args([
                "-c",
                "user.email=t@kb",
                "-c",
                "user.name=kb-test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .status()
            .expect("git runs")
            .success();
        assert!(ok, "git {args:?} failed");
    };
    git(&["init", "-q"]);
    let mut shas: Vec<String> = Vec::new();
    for i in 0..25 {
        std::fs::write(
            repo_dir.join(format!("f{i:02}.rs")),
            format!("// synthetic {i}\n"),
        )
        .unwrap();
        if i == 24 {
            for j in 0..40 {
                std::fs::write(repo_dir.join(format!("many{j:02}.rs")), "// one\n").unwrap();
            }
        }
        git(&["add", "."]);
        git(&["commit", "-q", "-m", &format!("c{i}")]);
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo_dir)
            .arg("rev-parse")
            .arg("HEAD")
            .output()
            .expect("git rev-parse")
            .stdout;
        shas.push(String::from_utf8(out).unwrap().trim().to_string());
    }
    let repo_root = repo_dir.to_string_lossy().to_string();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-nc", "nc-1", 1_000)).unwrap();
        let commits: Vec<SessionCommitRow> = (0..25)
            .map(|i| SessionCommitRow {
                artifact_id_session: "art-nc".into(),
                session_id: "nc-1".into(),
                seq: i as i64 + 1,
                kind: "commit".into(),
                sha: Some(shas[i as usize].clone()),
                subject: Some(format!("c{i}")),
                sha_full: Some(shas[i as usize].clone()),
                repo_root: Some(repo_root.clone()),
                resolved: true,
                author: None,
                parents: None,
                trailers: None,
            })
            .collect();
        db.session_commits_replace("art-nc", &commits).unwrap();
        // Oldest file (excluded by the cap) + files of the newest (covered).
        db.session_files_replace(
            "art-nc",
            &[
                file_row(
                    "art-nc",
                    "nc-1",
                    &repo_dir.join("f00.rs").to_string_lossy(),
                    "edit",
                ),
                file_row(
                    "art-nc",
                    "nc-1",
                    &repo_dir.join("f24.rs").to_string_lossy(),
                    "edit",
                ),
                file_row(
                    "art-nc",
                    "nc-1",
                    &repo_dir.join("many39.rs").to_string_lossy(),
                    "write",
                ),
            ],
        )
        .unwrap();
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/nc-1/card").await;
    assert_eq!(status, 200, "{card}");
    let nc = &card["outcome"]["not_committed"];
    assert_eq!(nc["commits_total"], 25);
    assert_eq!(nc["commits_considered"], 20, "newest twenty only");
    assert_eq!(nc["capped"], true);
    assert!(nc["caption"]
        .as_str()
        .unwrap_or_default()
        .contains("newest 20"));
    let files: Vec<&str> = nc["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    assert!(
        files.contains(&repo_dir.join("f00.rs").to_string_lossy().as_ref()),
        "the oldest commit's file is NOT covered by the newest-20 window: {files:?}"
    );
    assert!(
        !files
            .iter()
            .any(|f| f.ends_with("f24.rs") || f.ends_with("many39.rs")),
        "the newest commit's files ARE covered: {files:?}"
    );
}

/// Public + private comments on a touched in-corpus artifact, plus a
/// raised history row pointing at the private one: the private body
/// must never appear (both the `visible(Public)` open filter and the
/// raised leak guard).
#[tokio::test]
async fn private_comments_never_appear_in_card() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    const PRIVATE_MARKER: &str = "PRIVATE-NOTE-MARKER-9z2y";
    const PUBLIC_MARKER: &str = "public-note-marker-3k8m";
    let private_id;
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-com", "com-1", 1_000)).unwrap();
        let mut f = file_row("art-com", "com-1", "/work/alpha/touched.rs", "edit");
        f.in_corpus = true;
        f.target_kb = Some("smoke".into());
        f.target_artifact_id = Some("art-x".into());
        db.session_files_replace("art-com", &[f]).unwrap();
        let kb = KbName::new("smoke").unwrap();
        let mut review = kb_core::review::ReviewFile::empty_skeleton(&kb, "art-x", "Synthetic");
        review.add_comment(kb_core::review::NewComment {
            file: "a.html".into(),
            file_label: "a".into(),
            anchor: kb_core::review::Anchor::File,
            author: kb_core::review::Author::You,
            body: PUBLIC_MARKER.into(),
            choices: Vec::new(),
            attachments: Vec::new(),
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let added = review.add_comment(kb_core::review::NewComment {
            file: "a.html".into(),
            file_label: "a".into(),
            anchor: kb_core::review::Anchor::File,
            author: kb_core::review::Author::You,
            body: PRIVATE_MARKER.into(),
            choices: Vec::new(),
            attachments: Vec::new(),
            user: None,
            tags: Vec::new(),
            private: true,
        });
        private_id = added.id.clone();
        let review_path = paths.kb_review_dir(&kb).join("art-x.json");
        kb_core::review::save_atomic(&review_path, &review, None).expect("save review file");
        // A raised history row for the private comment, in the window.
        db.history_record_comment("art-x", &private_id, 1_200, "operator")
            .unwrap();
    }
    let (status, card, body) = get_json(&client, addr, "/api/sessions/com-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["comments"]["available"], true);
    assert_eq!(card["comments"]["open_count"], 1, "only the public comment");
    assert!(
        body.contains(PUBLIC_MARKER),
        "the public body rides the card"
    );
    assert!(
        !body.contains(PRIVATE_MARKER),
        "no private body (or title-row leak) on the card: {body}"
    );
    let raised_ids: Vec<&str> = card["comments"]["raised"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["comment_id"].as_str().unwrap())
        .collect();
    assert!(
        !raised_ids.contains(&private_id.as_str()),
        "the raised leak guard drops the private comment: {raised_ids:?}"
    );
}

/// Seed one session touching `art-x` whose sidecar holds ONE operator comment
/// and ONE comment typed through a reader link; returns the link row's id.
fn seed_operator_and_reader_link_comments(
    paths: &KbPaths,
    sid: &str,
    art_row: &str,
) -> (String, String) {
    let mut db = open_db(paths);
    db.sessions_upsert(&row(art_row, sid, 1_000)).unwrap();
    let mut f = file_row(art_row, sid, "/work/alpha/touched.rs", "edit");
    f.in_corpus = true;
    f.target_kb = Some("smoke".into());
    f.target_artifact_id = Some("art-x".into());
    db.session_files_replace(art_row, &[f]).unwrap();
    let kb = KbName::new("smoke").unwrap();
    let mut review = kb_core::review::ReviewFile::empty_skeleton(&kb, "art-x", "Synthetic");
    let mut add = |body: &str, user: Option<&str>| {
        review
            .add_comment(kb_core::review::NewComment {
                file: "a.html".into(),
                file_label: "a".into(),
                anchor: kb_core::review::Anchor::File,
                author: kb_core::review::Author::You,
                body: body.into(),
                choices: Vec::new(),
                attachments: Vec::new(),
                user: user.map(String::from),
                tags: Vec::new(),
                private: false,
            })
            .id
            .clone()
    };
    let operator_id = add("operator words", None);
    let link_id = add("link holder words", Some("kindle-pw.3214b89c@reader"));
    let review_path = paths.kb_review_dir(&kb).join("art-x.json");
    kb_core::review::save_atomic(&review_path, &review, None).expect("save review file");
    (operator_id, link_id)
}

fn comment_by_id<'a>(rows: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    rows.iter()
        .find(|c| c["comment_id"] == id)
        .unwrap_or_else(|| panic!("no comment {id} in {rows:?}"))
}

#[tokio::test]
async fn session_card_comments_carry_the_reader_link_user() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let (op, link) = seed_operator_and_reader_link_comments(&paths, "prov-1", "art-prov");
    let (status, card, _) = get_json(&client, addr, "/api/sessions/prov-1/card").await;
    assert_eq!(status, 200, "{card}");
    let open = card["comments"]["open"].as_array().unwrap();
    assert_eq!(
        comment_by_id(open, &link)["user"],
        "kindle-pw.3214b89c@reader"
    );
    assert!(comment_by_id(open, &op).get("user").is_none());
}

#[tokio::test]
async fn session_comments_carry_the_reader_link_user() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let (op, link) = seed_operator_and_reader_link_comments(&paths, "prov-2", "art-prov2");
    let (status, body, _) = get_json(&client, addr, "/api/sessions/prov-2/comments").await;
    assert_eq!(status, 200, "{body}");
    let rows = body["artifacts"][0]["comments"].as_array().unwrap();
    assert_eq!(
        comment_by_id(rows, &link)["user"],
        "kindle-pw.3214b89c@reader"
    );
    assert!(comment_by_id(rows, &op).get("user").is_none());
}

/// The readings window (first 20 of 23, newest first, per-artifact
/// dedup) and memory produced/pos accounting (produced docs carry the
/// session stamp; recall `pos` is preserved with NULL staying NULL).
#[tokio::test]
async fn readings_and_memory_lanes_window_and_pos() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-mem", "mem-1", 1_000)).unwrap();
        // 23 distinct artifacts opened in the window + one duplicate
        // open of one of them + one out-of-window open.
        for i in 0..23 {
            db.history_record_open(&format!("read-art-{i:02}"), 1_100 + i, None, "operator")
                .unwrap();
        }
        db.history_record_open("read-art-00", 1_200, None, "operator")
            .unwrap();
        db.history_record_open("read-art-late", 9_999, None, "operator")
            .unwrap();
        db.memory_recalls_replace(
            "art-mem",
            &[
                MemoryRecallRow {
                    memory_kb: "smoke".into(),
                    memory_id: "aaaaaaaaaaaa".into(),
                    session_id: "mem-1".into(),
                    turn_id: Some("t-1".into()),
                    recalled_at: Some(1_500),
                    artifact_id: "art-mem".into(),
                    used: true,
                    pos: Some(1),
                },
                MemoryRecallRow {
                    memory_kb: "smoke".into(),
                    memory_id: "bbbbbbbbbbbb".into(),
                    session_id: "mem-1".into(),
                    turn_id: Some("t-2".into()),
                    recalled_at: Some(1_600),
                    artifact_id: "art-mem".into(),
                    used: false,
                    pos: Some(2),
                },
                MemoryRecallRow {
                    memory_kb: "smoke".into(),
                    memory_id: "cccccccccccc".into(),
                    session_id: "mem-1".into(),
                    turn_id: None,
                    recalled_at: None,
                    artifact_id: "art-mem".into(),
                    used: false,
                    pos: None,
                },
            ],
        )
        .unwrap();
    }
    // Two produced memories stamped with this session.
    let corpus = _tmp.path().join("corpus");
    for (name, title) in [("mem-a.html", "Synthetic A"), ("mem-b.html", "Synthetic B")] {
        std::fs::write(
            corpus.join(name),
            format!(
                r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>{title}</title><meta name="kb-category" content="memory-user"><meta name="kb-session" content="mem-1"></head><body><h1>{title}</h1><p>body</p></body></html>"#
            ),
        )
        .unwrap();
    }
    // Poll until the indexer has ingested both.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let card = loop {
        let (_status, card, _) = get_json(&client, addr, "/api/sessions/mem-1/card").await;
        if card["memory"]["produced_total"].as_u64().unwrap_or(0) >= 2 {
            break card;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "produced docs never landed: {card}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    };
    let readings = &card["readings"];
    assert_eq!(readings["available"], true);
    assert_eq!(
        readings["total"], 23,
        "23 distinct, dup + out-of-window excluded"
    );
    assert_eq!(
        readings["items"].as_array().unwrap().len(),
        20,
        "first-20 window"
    );
    assert_eq!(
        readings["items"][0]["artifact_id"], "read-art-22",
        "newest first"
    );
    let memory = &card["memory"];
    assert_eq!(memory["available"], true);
    assert_eq!(memory["produced_total"], 2);
    assert_eq!(memory["produced"].as_array().unwrap().len(), 2);
    let recalled = memory["recalled"].as_array().unwrap();
    assert_eq!(recalled.len(), 3);
    // NULL-recalled_at sorts last; pos is preserved, NULL stays NULL.
    assert_eq!(recalled[0]["id"], "aaaaaaaaaaaa");
    assert_eq!(recalled[0]["pos"], 1);
    assert_eq!(recalled[1]["id"], "bbbbbbbbbbbb");
    assert_eq!(recalled[1]["pos"], 2);
    assert_eq!(recalled[2]["id"], "cccccccccccc");
    assert!(recalled[2].get("pos").is_none(), "NULL pos stays NULL");
}

/// FXA3 defect 2 — when every kb's reader for a lane fails, the lane
/// degrades (available:false + reason + 200, siblings intact). Without
/// the fix these report available:true with empty/zero data.
#[tokio::test]
async fn research_lane_degrades_when_its_reader_fails() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-r", "research-fail-1", 1_000))
            .unwrap();
        db.session_research_replace(
            "art-r",
            &[SessionResearchRow {
                artifact_id_session: "art-r".into(),
                session_id: "research-fail-1".into(),
                seq: 1,
                kind: "web".into(),
                query: "synthetic query".into(),
            }],
        )
        .unwrap();
    }
    drop_table(&paths, "smoke", "session_research");
    let (status, card, _) = get_json(&client, addr, "/api/sessions/research-fail-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["research"]["available"], false);
    assert_eq!(card["research"]["reason"], "research unreadable");
    assert_eq!(card["summary"]["available"], true);
    assert_eq!(card["files"]["available"], true);
}

#[tokio::test]
async fn readings_and_comments_degrade_when_their_reader_fails() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-d", "degrade-1", 1_000))
            .unwrap();
        db.history_record_open("read-art-1", 1_100, None, "operator")
            .unwrap();
    }
    drop_table(&paths, "smoke", "history");
    let (status, card, _) = get_json(&client, addr, "/api/sessions/degrade-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["readings"]["available"], false);
    assert_eq!(card["readings"]["reason"], "readings unreadable");
    // The comments lane's raised reader is the same `history` table.
    assert_eq!(card["comments"]["available"], false);
    assert_eq!(card["comments"]["reason"], "comments unreadable");
    assert_eq!(card["summary"]["available"], true);
    assert_eq!(card["memory"]["available"], true);
}

#[tokio::test]
async fn memory_lane_degrades_on_recall_reader_failure() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-mf", "mem-fail-1", 1_000))
            .unwrap();
    }
    drop_table(&paths, "smoke", "memory_recalls");
    let (status, card, _) = get_json(&client, addr, "/api/sessions/mem-fail-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["memory"]["available"], false);
    assert_eq!(card["memory"]["reason"], "memory unreadable");
    assert_eq!(card["summary"]["available"], true);
}

/// The "at minimum" boundary: a lane stays available when at least one
/// kb's reader answers — partial failure is not darkness.
#[tokio::test]
async fn research_lane_stays_available_with_one_healthy_kb() {
    let (_tmp, addr, paths) = boot_two_kbs().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_kb_db(&paths, "smoke");
        db.sessions_upsert(&row("art-p", "partial-1", 1_000))
            .unwrap();
        db.session_research_replace(
            "art-p",
            &[SessionResearchRow {
                artifact_id_session: "art-p".into(),
                session_id: "partial-1".into(),
                seq: 1,
                kind: "web".into(),
                query: "synthetic query".into(),
            }],
        )
        .unwrap();
    }
    drop_table(&paths, "other", "session_research");
    let (status, card, _) = get_json(&client, addr, "/api/sessions/partial-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["research"]["available"], true);
    assert_eq!(card["research"]["total"], 1, "the healthy kb's data rides");
}

/// FXA3 defect 5: the same child session id captured in two kbs counts
/// once (first-wins on the list count map, id union on the card total
/// and page). Summing would report 2 everywhere.
#[tokio::test]
async fn cross_kb_child_count_dedupes_by_session_id() {
    let (_tmp, addr, paths) = boot_two_kbs().await;
    let client = reqwest::Client::new();
    {
        let mut smoke = open_kb_db(&paths, "smoke");
        smoke
            .sessions_upsert(&row("art-xroot", "xroot-1", 1_000))
            .unwrap();
        let mut dup_smoke = row("art-dup-smoke", "dup-child", 1_100);
        dup_smoke.root_session_id = Some("xroot-1".into());
        dup_smoke.parent_session_id = Some("xroot-1".into());
        smoke.sessions_upsert(&dup_smoke).unwrap();
        // The SAME child session id captured in the second kb.
        let mut other = open_kb_db(&paths, "other");
        let mut dup_other = row("art-dup-other", "dup-child", 1_100);
        dup_other.root_session_id = Some("xroot-1".into());
        dup_other.parent_session_id = Some("xroot-1".into());
        other.sessions_upsert(&dup_other).unwrap();
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/xroot-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["children"]["total"], 1, "one child, not two");
    assert_eq!(card["children"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(card["summary"]["child_total"], 1);
    let (status, v, _) = get_json(&client, addr, "/api/sessions?limit=100&tree=flat").await;
    assert_eq!(status, 200, "{v}");
    let root = v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == "xroot-1")
        .expect("root row on the list");
    assert_eq!(root["child_count"], 1, "list agrees with the card");
}

/// FXA3 defect 3: threads rows carry the derived child_count like the
/// list and detail routes. Without the annotate call every row reports 0.
#[tokio::test]
async fn threads_rows_carry_child_count() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        let mut r = row("art-tr", "thread-root", 1_000);
        r.cwd = Some("/work/thread".into());
        db.sessions_upsert(&r).unwrap();
        let mut c = row("art-tc", "thread-child", 1_100);
        c.cwd = Some("/work/thread".into());
        c.root_session_id = Some("thread-root".into());
        c.parent_session_id = Some("thread-root".into());
        db.sessions_upsert(&c).unwrap();
    }
    let (status, v, _) = get_json(&client, addr, "/api/sessions/threads").await;
    assert_eq!(status, 200, "{v}");
    let thread = v["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["folder"] == "/work/thread")
        .expect("the /work/thread thread");
    let root = thread["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == "thread-root")
        .expect("root row in the thread");
    assert_eq!(
        root["child_count"], 1,
        "threads rows are annotated like list rows: {thread}"
    );
}

/// NOKIMI — kimi support was removed, but a deployed corpus may still hold a
/// capture whose stored `sessions.harness` is `kimi`. No migration rewrites
/// it: the list and the card must still serve it (label verbatim, an honest
/// not-resumable `resume`, no 4xx), while a NEW claim of that harness is
/// refused like any unknown one — as a `?harness=` filter and as a beat.
#[tokio::test]
async fn a_legacy_kimi_row_stays_readable_and_new_kimi_input_is_refused() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        let mut r = row("art-kimi", "legacy-kimi-1", 1_000);
        r.harness = "kimi".into();
        db.sessions_upsert(&r).unwrap();
    }
    // The unfiltered list still carries the row, verbatim label, honest resume.
    let (status, v, _) = get_json(&client, addr, "/api/sessions?limit=100").await;
    assert_eq!(status, 200, "{v}");
    let legacy = v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == "legacy-kimi-1")
        .expect("the legacy kimi row is listed");
    assert_eq!(legacy["harness"], "kimi");
    let resume = legacy["resume"].as_str().unwrap();
    assert!(resume.contains("not resumable"), "{resume}");
    // The card reads it too.
    let (status, card, _) = get_json(&client, addr, "/api/sessions/legacy-kimi-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["artifact_id"], "art-kimi");
    // It is no longer offered as a filter value: an explicit token 400s with
    // the problem body naming the value, and `omp` (control) still serves.
    let (status, v, _) = get_json(&client, addr, "/api/sessions?harness=kimi").await;
    assert_eq!(status, 400, "{v}");
    assert_eq!(v["type"], "urn:kb:errors:bad-request", "{v}");
    let detail = v["detail"].as_str().unwrap();
    assert!(detail.contains("unknown harness filter value"), "{detail}");
    assert!(detail.contains("kimi"), "{detail}");
    let (status, v, _) = get_json(&client, addr, "/api/sessions?harness=omp").await;
    assert_eq!(status, 200, "{v}");
    // A beat claiming kimi is an unknown harness, like any other.
    let beat_body = |harness: &str, sid: &str| {
        json!({
            "session_id": sid,
            "harness": harness,
            "event": "prompt",
            "at": "2026-11-17T00:00:00Z",
        })
    };
    let beat = client
        .post(url(addr, "/api/sessions/beat"))
        .json(&beat_body("kimi", "new-kimi-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(beat.status().as_u16(), 400);
    let problem: Value = beat.json().await.unwrap();
    assert_eq!(problem["type"], "urn:kb:errors:bad-request", "{problem}");
    let detail = problem["detail"].as_str().unwrap();
    assert!(detail.contains("unknown beat harness"), "{detail}");
    assert!(detail.contains("kimi"), "{detail}");
    // Control: the identical beat from `omp` is accepted.
    let ok = client
        .post(url(addr, "/api/sessions/beat"))
        .json(&beat_body("omp", "new-omp-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status().as_u16(), 200, "omp control beat");
}

// ===== FUWEBOPEN: the live-only card ==========================================

async fn post_beat(client: &reqwest::Client, addr: std::net::SocketAddr, body: Value) {
    let resp = client
        .post(url(addr, "/api/sessions/beat"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "beat: {:?}", resp.text().await);
}

fn beat(sid: &str, event: &str) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    m.insert("v".into(), json!(1));
    m.insert("session_id".into(), json!(sid));
    m.insert("harness".into(), json!("claude"));
    m.insert("event".into(), json!(event));
    m.insert("at".into(), json!(chrono::Utc::now().to_rfc3339()));
    m
}

/// A beat-only session bound to a kb-term terminal answers 200 with a
/// live-only card: the marker is set, the terminal lane is the registry
/// lane, every capture-backed lane says "no capture yet", and the scrub
/// floor holds (no absolute cwd, no last_line anywhere on the wire).
#[tokio::test]
async fn a_beat_only_bound_session_gets_a_live_only_card() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), runner_list_reply(&["abc123"]));
    let fake_dir = tempfile::tempdir().unwrap();
    let fake = spawn_fake_runner(fake_dir.path(), replies);
    let (_tmp, addr, _paths) = boot_terminal(fake.socket.clone()).await;
    let client = reqwest::Client::new();
    let resp = client
        .get(url(addr, "/api/terms"))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let mut b = beat("live-only-1", "start");
    b.insert("term".into(), json!("abc123"));
    b.insert("pid".into(), json!(4242));
    b.insert("cwd".into(), json!("/work/private/deep/projname"));
    b.insert("last_line".into(), json!("PRIVATE-LAST-LINE-TEXT"));
    b.insert("model".into(), json!("model-x"));
    post_beat(&client, addr, Value::Object(b)).await;

    let (status, card, body) = get_json(&client, addr, "/api/sessions/live-only-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["schema"], "kb-session-card/1");
    assert_eq!(card["capture_pending"], true, "{card}");
    assert_eq!(card["session_id"], "live-only-1");
    assert_eq!(card["kb"], "");
    assert_eq!(card["artifact_id"], "");
    // Summary from the registry row.
    assert_eq!(card["summary"]["available"], true);
    assert_eq!(card["summary"]["harness"], "claude");
    assert_eq!(card["summary"]["project_slug"], "projname");
    assert_eq!(card["summary"]["resume"], "claude -r live-only-1");
    assert!(card["summary"].get("resume_in_folder").is_none(), "{card}");
    // Live lane from the registry.
    assert_eq!(card["live"]["available"], true, "{card}");
    assert_eq!(card["live"]["state"], "working", "{card}");
    // The ONE terminal_lane path.
    assert_eq!(card["terminal"]["available"], true, "{card}");
    assert_eq!(card["terminal"]["term_id"], "abc123", "{card}");
    assert_eq!(card["terminal"]["admitted"], true, "{card}");
    // Every capture-backed lane is empty with the one reason.
    for lane in [
        "outcome",
        "files",
        "decisions",
        "commits",
        "research",
        "comments",
        "readings",
        "memory",
        "slate",
        "children",
        "stats",
    ] {
        assert_eq!(card[lane]["available"], false, "{lane}: {card}");
        assert_eq!(card[lane]["reason"], "no capture yet", "{lane}: {card}");
    }
    // The scrub floor: never more than live-status. No absolute cwd, no
    // last_line, no model anywhere on the wire (text included).
    for leak in ["/work/private", "PRIVATE-LAST-LINE-TEXT", "model-x"] {
        assert!(!body.contains(leak), "{leak} leaked into the card: {body}");
    }
    let text = card["text"].as_str().unwrap();
    assert!(text.contains("capture: pending"), "{text}");
    assert!(text.contains("terminal: abc123"), "{text}");
}

/// A beat-only session with no terminal gets a live-only card whose
/// terminal lane honestly says it is not running in kb-term.
#[tokio::test]
async fn a_beat_only_unbound_session_gets_a_live_only_card_without_a_terminal() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), runner_list_reply(&[]));
    let fake_dir = tempfile::tempdir().unwrap();
    let fake = spawn_fake_runner(fake_dir.path(), replies);
    let (_tmp, addr, _paths) = boot_terminal(fake.socket.clone()).await;
    let client = reqwest::Client::new();
    post_beat(&client, addr, Value::Object(beat("live-only-2", "start"))).await;
    let (status, card, _) = get_json(&client, addr, "/api/sessions/live-only-2/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["capture_pending"], true, "{card}");
    assert_eq!(card["terminal"]["available"], false, "{card}");
    assert_eq!(
        card["terminal"]["reason"], "not running in kb-term",
        "{card}"
    );
}

/// A sid known to neither the capture rows nor the live registry is a 404.
#[tokio::test]
async fn a_sid_known_to_neither_rows_nor_registry_is_a_404() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    post_beat(&client, addr, Value::Object(beat("someone-else", "start"))).await;
    let (status, _, _) = get_json(&client, addr, "/api/sessions/nobody/card").await;
    assert_eq!(status, 404);
}

/// A capture-backed card is byte-identical to the pre-FUWEBOPEN wire: no
/// `capture_pending` key, even when the registry ALSO knows the sid, and a
/// live-only card becomes that full card the moment the capture row lands.
#[tokio::test]
async fn a_capture_backed_card_has_no_marker_and_wins_over_the_registry() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    post_beat(&client, addr, Value::Object(beat("cap-live-1", "start"))).await;
    let (status, pending, _) = get_json(&client, addr, "/api/sessions/cap-live-1/card").await;
    assert_eq!(status, 200);
    assert_eq!(pending["capture_pending"], true);
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-cap", "cap-live-1", 1_000))
            .unwrap();
        seed_file(&mut db, "art-cap", "cap-live-1", 2);
    }
    let (status, card, body) = get_json(&client, addr, "/api/sessions/cap-live-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert!(
        !body.contains("capture_pending"),
        "a capture-backed card must not carry the marker: {body}"
    );
    assert_eq!(card["artifact_id"], "art-cap");
    assert_eq!(card["files"]["total"], 2);
    assert_eq!(card["live"]["available"], true);
}

/// The live-only card persists nothing: reading it twice leaves the
/// capture-backed session list without the sid.
#[tokio::test]
async fn reading_a_live_only_card_writes_no_session_row() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    post_beat(&client, addr, Value::Object(beat("no-persist-1", "start"))).await;
    for _ in 0..2 {
        let (status, _, _) = get_json(&client, addr, "/api/sessions/no-persist-1/card").await;
        assert_eq!(status, 200);
    }
    let (status, list, _) = get_json(&client, addr, "/api/sessions").await;
    assert_eq!(status, 200);
    assert!(
        !list.to_string().contains("no-persist-1"),
        "no capture-backed row may appear: {list}"
    );
}

/// FUMINSERVER — a terminal beat (`term` + `pid`) on a daemon whose
/// `[terminal]` tier is OFF never yields a terminal lane or binding on the
/// live-only card, and the daemon still hides the tier (bodiless 404).
#[tokio::test]
async fn a_terminal_beat_with_the_tier_off_yields_no_terminal_lane_on_a_live_only_card() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let mut b = beat("tier-off-1", "start");
    b.insert("term".into(), json!("abc123"));
    b.insert("pid".into(), json!(4242));
    post_beat(&client, addr, Value::Object(b)).await;
    let (status, card, body) = get_json(&client, addr, "/api/sessions/tier-off-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["capture_pending"], true, "{card}");
    assert_eq!(card["terminal"]["available"], false, "{card}");
    assert_eq!(card["terminal"]["reason"], "terminal disabled", "{card}");
    assert_eq!(card["terminal"]["admitted"], false, "{card}");
    for key in ["term_id", "harness", "state", "blocked", "via"] {
        assert!(card["terminal"].get(key).is_none(), "{key} leaked: {card}");
    }
    assert!(!body.contains("abc123"), "the term id leaked: {body}");
    let text = card["text"].as_str().unwrap();
    assert!(!text.contains("abc123"), "{text}");
    // The tier itself stays invisible.
    let resp = client
        .get(url(addr, "/api/terms"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
}

/// FUMINSERVER — a caller the terminal gate would refuse (a token caller,
/// by default) sees `admitted: false` on a live-only card, so the SPA
/// offers no Open affordance, and the lane carries no field beyond the
/// closed registry-derived set (never a URL, socket or ticket).
#[tokio::test]
async fn a_non_admitted_caller_sees_no_terminal_affordance_on_a_live_only_card() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), runner_list_reply(&["abc123"]));
    let fake_dir = tempfile::tempdir().unwrap();
    let fake = spawn_fake_runner(fake_dir.path(), replies);
    let (_tmp, addr, _paths) = boot_terminal(fake.socket.clone()).await;
    let client = reqwest::Client::new();
    let mut b = beat("non-admitted-1", "start");
    b.insert("term".into(), json!("abc123"));
    b.insert("pid".into(), json!(4242));
    post_beat(&client, addr, Value::Object(b)).await;
    // Control: the loopback operator is admitted.
    let (_, card, _) = get_json(&client, addr, "/api/sessions/non-admitted-1/card").await;
    assert_eq!(card["terminal"]["admitted"], true, "{card}");
    // The token caller is not.
    let resp = client
        .get(url(addr, "/api/sessions/non-admitted-1/card"))
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let card: Value = resp.json().await.unwrap();
    assert_eq!(card["capture_pending"], true, "{card}");
    assert_eq!(card["terminal"]["admitted"], false, "{card}");
    let allowed = [
        "available",
        "reason",
        "term_id",
        "harness",
        "state",
        "blocked",
        "admitted",
        "via",
    ];
    for key in card["terminal"].as_object().unwrap().keys() {
        assert!(allowed.contains(&key.as_str()), "unexpected field {key}");
    }
}

/// The resume line with its folder: the one the session was started in, for
/// Claude only, and always the folder of the session the id names (a subagent's
/// root, a later part's first part). A token caller gets none, and `resume` is
/// the same for everybody.
#[tokio::test]
async fn the_resume_line_names_the_folder_of_the_session_its_id_names() {
    let fake_dir = tempfile::tempdir().unwrap();
    let replies =
        std::collections::HashMap::from([("list".to_string(), runner_list_reply(&["abc123"]))]);
    let fake = spawn_fake_runner(fake_dir.path(), replies);
    let (_tmp, addr, paths) = boot_terminal(fake.socket.clone()).await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        let mut put = |sid: &str, cwd: Option<&str>, edit: &dyn Fn(&mut SessionRow)| {
            let mut r = row(&format!("art-{sid}"), sid, 1_000);
            r.cwd = cwd.map(str::to_string);
            edit(&mut r);
            db.sessions_upsert(&r).unwrap();
        };
        put("one", Some("/work/my dir"), &|_| {});
        // Most of its work was in a folder below the one it was started in.
        put("moved", Some("/work/alpha/web"), &|r| {
            r.all_cwds = Some(r#"["/work/alpha","/work/alpha/web"]"#.into());
        });
        put("child", Some("/work/elsewhere"), &|r| {
            r.root_session_id = Some("moved".into());
            r.parent_session_id = Some("moved".into());
        });
        put("one-p02", Some("/work/elsewhere"), &|r| {
            r.segment_of = Some("one".into());
            r.segment_idx = Some(2);
        });
        put("orphan", Some("/work/elsewhere"), &|r| {
            r.root_session_id = Some("never-captured".into());
        });
        put("nowhere", None, &|_| {});
        put("newline", Some("/work/a\nb"), &|_| {});
        // The list of its folders cannot be read: `cwd` may be a later one.
        put("unreadable", Some("/work/alpha"), &|r| {
            r.all_cwds = Some("not json".into());
        });
        put("omp-1", Some("/work/alpha"), &|r| r.harness = "omp".into());
    }
    for (sid, resume, with_folder) in [
        (
            "one",
            "claude -r one",
            Some("cd '/work/my dir' && claude -r one"),
        ),
        (
            "moved",
            "claude -r moved",
            Some("cd '/work/alpha' && claude -r moved"),
        ),
        (
            "child",
            "claude -r moved",
            Some("cd '/work/alpha' && claude -r moved"),
        ),
        (
            "one-p02",
            "claude -r one",
            Some("cd '/work/my dir' && claude -r one"),
        ),
        ("orphan", "claude -r never-captured", None),
        ("nowhere", "claude -r nowhere", None),
        ("newline", "claude -r newline", None),
        ("unreadable", "claude -r unreadable", None),
        ("omp-1", "omp -r omp-1", None),
    ] {
        let path = format!("/api/sessions/{sid}/card");
        let (status, card, _) = get_json(&client, addr, &path).await;
        assert_eq!(status, 200, "{card}");
        assert_eq!(card["summary"]["resume"], resume, "{sid}");
        assert_eq!(
            card["summary"]
                .get("resume_in_folder")
                .and_then(Value::as_str),
            with_folder,
            "{sid}"
        );

        let resp = client
            .get(url(addr, &path))
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let card: Value = resp.json().await.unwrap();
        assert_eq!(card["terminal"]["admitted"], false, "{sid}");
        assert_eq!(card["summary"]["resume"], resume, "{sid}");
        assert!(card["summary"].get("resume_in_folder").is_none(), "{sid}");
    }
}

/// FUMINSERVER — the capture row ALWAYS wins over the registry row. A
/// registry row alone answers the live-only card; the capture row's
/// arrival flips the same sid to the full card (no marker, capture lanes).
#[tokio::test]
async fn a_registry_row_alone_is_live_only_and_the_capture_row_flips_it_to_the_full_card() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    post_beat(&client, addr, Value::Object(beat("flip-1", "start"))).await;
    let (status, card, _) = get_json(&client, addr, "/api/sessions/flip-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["capture_pending"], true, "{card}");
    assert_eq!(card["files"]["available"], false, "{card}");
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-flip", "flip-1", 1_000))
            .unwrap();
        seed_file(&mut db, "art-flip", "flip-1", 3);
    }
    let (status, card, body) = get_json(&client, addr, "/api/sessions/flip-1/card").await;
    assert_eq!(status, 200, "{card}");
    assert!(!body.contains("capture_pending"), "{body}");
    assert_eq!(card["artifact_id"], "art-flip");
    assert_eq!(card["files"]["total"], 3);
}

// ---------------------------------------------------------------------------
// STATSX4 — the `stats` lane over a synthetic capture on disk.
// ---------------------------------------------------------------------------

/// Write a minimal capture envelope (`<pre>` = the escaped JSONL) at the row's
/// `source_relative`, under the boot corpus.
fn write_capture(tmp: &tempfile::TempDir, source_relative: &str, jsonl: &str) {
    let esc = jsonl
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let path = tmp.path().join("corpus").join(source_relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("<html><body><pre>{esc}</pre></body></html>")).unwrap();
}

fn claude_line(n: u32, role: &str, ts: &str, msg_id: &str, out: u64) -> String {
    if role == "user" {
        return format!(
            r#"{{"type":"user","uuid":"su-{n}","timestamp":"{ts}","message":{{"role":"user","content":"prompt {n}"}}}}"#
        );
    }
    format!(
        r#"{{"type":"assistant","uuid":"sa-{n}","timestamp":"{ts}","message":{{"id":"{msg_id}","role":"assistant","model":"synthetic-model","content":[{{"type":"text","text":"x"}}],"usage":{{"input_tokens":10,"output_tokens":{out},"cache_read_input_tokens":100,"cache_creation_input_tokens":5}}}}}}"#
    )
}

#[tokio::test]
async fn stats_lane_dedupes_block_repeats_and_never_carries_a_claude_cost() {
    let (tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let r = row("art-st", "st-1", 1_000);
    let jsonl = [
        claude_line(1, "user", "2026-01-01T00:00:00Z", "", 0),
        claude_line(2, "assistant", "2026-01-01T00:00:10Z", "msg_a", 7),
        claude_line(3, "assistant", "2026-01-01T00:00:10Z", "msg_a", 7),
        claude_line(4, "user", "2026-01-01T00:01:00Z", "", 0),
        claude_line(5, "assistant", "2026-01-01T00:01:10Z", "msg_b", 3),
    ]
    .join("\n");
    write_capture(&tmp, &r.source_relative, &jsonl);
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&r).unwrap();
    }
    let (status, card, b1) = get_json(&client, addr, "/api/sessions/st-1/card").await;
    assert_eq!(status, 200, "{card}");
    let lane = &card["stats"];
    assert_eq!(lane["available"], true, "{card}");
    assert_eq!(lane["model"], "synthetic-model");
    let st = &lane["stats"];
    assert_eq!(st["output_tokens"], 10, "block repeats counted once: {st}");
    assert_eq!(st["input_tokens"], 20);
    assert_eq!(st["assistant_messages"], 2);
    assert_eq!(st["turns"], 2);
    // Context now = the LAST record (10 + 100 + 5), not a sum or a max.
    assert_eq!(st["context_tokens"], 115);
    assert!(
        st["cost_usd"].is_null(),
        "Claude cost is never estimated: {st}"
    );
    // Memo proof: a repeat read must NOT re-parse the capture (byte equality
    // alone would also hold for a deterministic recompute). The counter is
    // process-wide; the suite runs one test per process under nextest.
    let before =
        kb_server::routes::session_card::STATS_BUILDS.load(std::sync::atomic::Ordering::Relaxed);
    let (_, _, b2) = get_json(&client, addr, "/api/sessions/st-1/card").await;
    let after =
        kb_server::routes::session_card::STATS_BUILDS.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(b1, b2);
    assert_eq!(
        after, before,
        "repeat read re-parsed the capture (no memo hit)"
    );
    // A re-capture in the SAME second with the same ended_at but a different
    // body must miss the memo (length/mtime are part of the key).
    let jsonl2 = [
        jsonl.clone(),
        claude_line(6, "assistant", "2026-01-01T00:01:20Z", "msg_c", 4),
    ]
    .join("\n");
    write_capture(&tmp, &r.source_relative, &jsonl2);
    let (_, card3, _) = get_json(&client, addr, "/api/sessions/st-1/card").await;
    assert_eq!(card3["stats"]["stats"]["output_tokens"], 14, "{card3}");
}

#[tokio::test]
async fn stats_lane_carries_omp_reported_cost_once_per_response() {
    let (tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let mut r = row("art-omp", "st-omp", 1_000);
    r.harness = "omp".into();
    let line = |n: u32, rid: &str, cost: f64, ctx: u64| {
        format!(
            r#"{{"type":"assistant","uuid":"so-{n}","timestamp":"2026-01-01T00:00:{n:02}Z","message":{{"role":"assistant","model":"synthetic-model","content":[{{"type":"text","text":"x"}}],"usage":{{"input_tokens":50,"output_tokens":6}},"harness_usage":{{"schema":"omp-usage/1","response_id":"{rid}","input":11,"output":6,"cache_read":40,"cache_write":2,"cost":{{"total":{cost}}},"context":{{"prompt_tokens":{ctx}}}}}}}}}"#
        )
    };
    let jsonl = [
        line(1, "r1", 0.25, 5000),
        line(2, "r1", 0.25, 5000),
        line(3, "r2", 0.5, 1200),
    ]
    .join("\n");
    write_capture(&tmp, &r.source_relative, &jsonl);
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&r).unwrap();
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/st-omp/card").await;
    assert_eq!(status, 200, "{card}");
    let st = &card["stats"]["stats"];
    assert_eq!(st["cost_usd"], 0.75, "{st}");
    assert_eq!(st["context_tokens"], 1200, "{st}");
    assert_eq!(st["cache_read_tokens"], 80);
}

#[tokio::test]
async fn stats_lane_carries_claude_reported_cost() {
    let (tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let r = row("art-cc", "st-cc", 1_000);
    let jsonl = [
        r#"{"type":"user","uuid":"cc-1","timestamp":"2026-01-01T00:00:05Z","message":{"role":"user","content":"hi"}}"#,
        r#"{"type":"assistant","uuid":"cc-2","timestamp":"2026-01-01T00:01:10Z","message":{"id":"m1","role":"assistant","model":"synthetic-model","content":[{"type":"text","text":"x"}],"usage":{"input_tokens":5,"output_tokens":6}}}"#,
        r#"{"type":"cost-state","sessionId":"st-cc","totalCostUSD":1.25,"startTime":1767225600000}"#,
    ]
    .join("\n");
    write_capture(&tmp, &r.source_relative, &jsonl);
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&r).unwrap();
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/st-cc/card").await;
    assert_eq!(status, 200, "{card}");
    let st = &card["stats"]["stats"];
    assert_eq!(st["cost_usd"], 1.25, "{st}");
    assert_eq!(st["cost_reported_at"], "2026-01-01T00:01:10Z", "{st}");
}

#[tokio::test]
async fn an_unreadable_capture_drops_the_stats_lane_only() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-nf", "st-nf", 1_000)).unwrap();
        seed_file(&mut db, "art-nf", "st-nf", 1);
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/st-nf/card").await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["stats"]["available"], false, "{card}");
    assert_eq!(card["stats"]["reason"], "capture unreadable");
    assert!(card["stats"].get("stats").is_none());
    assert_eq!(card["summary"]["available"], true);
    assert_eq!(card["files"]["available"], true);
    assert_eq!(card["outcome"]["available"], true);
}

/// The pre-existing card surface is untouched by the stats lane: the key set
/// minus `stats` is exactly the pre-STATSX4 set, in order, and the rendered
/// `text` never mentions the lane.
#[tokio::test]
async fn stats_lane_is_purely_additive_over_the_existing_card_surface() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&row("art-add", "st-add", 1_000))
            .unwrap();
        seed_file(&mut db, "art-add", "st-add", 1);
    }
    let (status, card, _) = get_json(&client, addr, "/api/sessions/st-add/card").await;
    assert_eq!(status, 200, "{card}");
    let keys: Vec<&str> = card
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.as_str())
        .collect();
    let mut expected = vec![
        "children",
        "comments",
        "commits",
        "control",
        "decisions",
        "files",
        "kb",
        "artifact_id",
        "live",
        "memory",
        "outcome",
        "readings",
        "research",
        "schema",
        "session_id",
        "slate",
        "summary",
        "terminal",
        "text",
    ];
    let mut without: Vec<&str> = keys.iter().copied().filter(|k| *k != "stats").collect();
    without.sort_unstable();
    expected.sort_unstable();
    assert_eq!(without, expected, "{card}");
    assert!(keys.contains(&"stats"));
    assert!(!card["text"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("stats"));
}
