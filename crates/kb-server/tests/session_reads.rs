//! How much storage work the session reads do, and that doing less of it does
//! not change what they answer.
//!
//! A daemon over two corpora records every storage message each of them receives
//! (`MessageTap`). Session rows and page opens are seeded straight into each
//! corpus's database, the way the enrichment hook and the history route write
//! them. The periodic reconcile is off, so nothing else moves while a test counts.

mod common;

use kb_core::config::{DaemonSection, DefaultsSection, KbConfig, KbSection, UiSection};
use kb_core::paths::KbPaths;
use kb_core::storage::actor::{MessageClass, MessageTap};
use kb_core::storage::schema::Doc;
use kb_core::storage::sqlite::{Db, SessionRow};
use kb_core::types::KbName;
use kb_server::KbHandles;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

const KBS: [&str; 2] = ["alpha", "beta"];
const PAGES: usize = 15;

struct Daemon {
    tmp: tempfile::TempDir,
    addr: SocketAddr,
    paths: KbPaths,
    taps: BTreeMap<&'static str, Arc<MessageTap>>,
    handles: Arc<KbHandles>,
}

fn section(path: PathBuf) -> KbSection {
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
        reconcile_secs: Some(0),
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    }
}

fn page_file(i: usize) -> String {
    format!("page-{i:02}.html")
}

fn page_title(kb: &str, i: usize) -> String {
    format!("{kb} page {i:02}")
}

/// A daemon whose corpora each hold `PAGES` indexed pages.
async fn boot() -> Daemon {
    boot_over(&KBS).await
}

async fn boot_over(kbs: &[&'static str]) -> Daemon {
    let tmp = tempfile::tempdir().unwrap();
    let daemon_name = format!(
        "reads-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name.clone());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    let mut taps = BTreeMap::new();
    for &kb in kbs {
        let dir = tmp.path().join(kb);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..PAGES {
            let title = page_title(kb, i);
            let html = format!(
                "<!DOCTYPE html><html><head><title>{title}</title></head>\
                 <body><h1>{title}</h1><p>a page</p></body></html>"
            );
            std::fs::write(dir.join(page_file(i)), html).unwrap();
        }
        let name = KbName::new(kb).unwrap();
        taps.insert(kb, MessageTap::attach(&paths.kb_sqlite(&name)));
        kb_map.insert(name, section(dir));
    }
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name),
        },
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        kb: kb_map,
        ..Default::default()
    };
    let (addr, _task, handles) = kb_server::serve_on_random_port_with_handles(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    for &kb in kbs {
        common::wait_docs_listed(addr, kb, PAGES).await;
    }
    Daemon {
        tmp,
        addr,
        paths,
        taps,
        handles,
    }
}

impl Daemon {
    async fn get(&self, path: &str) -> Value {
        let resp = reqwest::get(format!("http://{}{path}", self.addr))
            .await
            .unwrap();
        let status = resp.status();
        let body: Value = resp.json().await.unwrap();
        assert!(status.is_success(), "GET {path}: {status} {body}");
        body
    }

    fn db(&self, kb: &str) -> Db {
        Db::open(&self.paths.kb_sqlite(&KbName::new(kb).unwrap())).unwrap()
    }

    /// A captured session of the first corpus that ran from `from` to `to`.
    fn seed_session(&self, sid: &str, from: i64, to: i64) {
        self.db(KBS[0])
            .sessions_upsert(&SessionRow {
                artifact_id: format!("capture-{sid}"),
                session_id: sid.to_string(),
                started_at: from,
                ended_at: to,
                source_relative: format!("{sid}.html"),
                harness: "claude".to_string(),
                ..Default::default()
            })
            .unwrap();
    }

    /// Open the first `n` pages of both corpora in turn, from `from` on, and
    /// answer the reading rows owed for them, newest first.
    async fn open_pages(&self, n: usize, from: i64) -> Vec<Value> {
        let mut owed = Vec::new();
        for (k, kb) in KBS.into_iter().enumerate() {
            let docs = self.get(&format!("/api/kb/{kb}/docs?limit=200")).await;
            let docs = docs.as_array().unwrap();
            let mut db = self.db(kb);
            for i in 0..n {
                let title = page_title(kb, i);
                let doc = docs.iter().find(|d| d["title"] == title.as_str());
                let id = doc.unwrap()["id"].as_str().unwrap();
                let at = from + (i * KBS.len() + k) as i64;
                let visit = db.history_record_open(id, at, None, "operator").unwrap();
                db.history_update_scroll(visit.id, 40, 100, at).unwrap();
                db.reading_set_active(visit.id, 1, Some("risks"), at)
                    .unwrap();
                owed.push(json!({
                    "kb": kb,
                    "artifact_id": id,
                    "title": title,
                    "source_relative": page_file(i),
                    "opened_at": at,
                    "read_pct": 40,
                    "last_section": "risks",
                }));
            }
        }
        owed.sort_by_key(|r| std::cmp::Reverse(r["opened_at"].as_i64()));
        owed
    }

    fn drain(&self) {
        for tap in self.taps.values() {
            tap.take();
        }
    }

    /// Per corpus, the messages since the last count that are neither session
    /// table reads nor a check of what the corpus holds.
    fn lookups(&self) -> Vec<usize> {
        let count = |tap: &Arc<MessageTap>| {
            let seen = tap.take();
            seen.iter().filter(|c| **c == MessageClass::Other).count()
        };
        self.taps.values().map(count).collect()
    }

    async fn memory_count(&self, sid: &str) -> u64 {
        let list = self.get("/api/sessions").await;
        let rows = list["sessions"].as_array().unwrap();
        let row = rows.iter().find(|r| r["session_id"] == sid);
        row.unwrap()["memory_count"].as_u64().unwrap()
    }

    fn write_memory(&self, kb: &str, file: &str, sid: &str) {
        let html = format!(
            "<!DOCTYPE html><html><head><title>{file}</title>\
             <meta name=\"kb-category\" content=\"memory-user\">\
             <meta name=\"kb-session\" content=\"{sid}\"></head>\
             <body><h1>{file}</h1><p>a fact</p></body></html>"
        );
        std::fs::write(self.tmp.path().join(kb).join(file), html).unwrap();
    }
}

/// However many pages were open during a session, each corpus is asked for its
/// titles once and for its reading progress once, and every row is still there.
#[tokio::test]
async fn readings_cost_one_lookup_pair_per_corpus() {
    let d = boot().await;
    let mut owed = d.open_pages(PAGES, 10_000).await;
    // An artifact that was deleted since keeps its row, without a title.
    let gone = "gone";
    d.db(KBS[0])
        .history_record_open(gone, 10_500, None, "operator")
        .unwrap();
    owed.insert(
        0,
        json!({"kb": KBS[0], "artifact_id": gone, "opened_at": 10_500, "read_pct": 0}),
    );
    d.seed_session("s-many", 10_000, 20_000);
    d.open_pages(1, 110_000).await;
    d.seed_session("s-few", 110_000, 120_000);

    // The opens of the window, the titles, the progress.
    let body = common::poll_until("three lookups per corpus for /readings", || async {
        d.drain();
        let body = d.get("/api/sessions/s-many/readings").await;
        (d.lookups() == [3, 3]).then_some(body)
    })
    .await;
    assert_eq!(body["readings"], Value::Array(owed.clone()));

    // A card has other lanes, so it is compared with a card of two readings.
    let card = common::poll_until("a card cost that ignores the readings", || async {
        d.drain();
        d.get("/api/sessions/s-few/card").await;
        let few = d.lookups();
        let card = d.get("/api/sessions/s-many/card").await;
        (d.lookups() == few).then_some(card)
    })
    .await;
    assert_eq!(card["readings"]["total"], owed.len());
    let mut shown = owed[..20].to_vec();
    for row in &mut shown {
        row["read_pct"] = json!(row["read_pct"].as_f64());
    }
    assert_eq!(card["readings"]["items"], Value::Array(shown));
}

/// Listing sessions again scans no corpus for their memories, and a memory
/// written in between is counted by the next list.
#[tokio::test]
async fn memory_counts_are_read_once_per_change() {
    let d = boot().await;
    d.seed_session("s-mem", 10_000, 20_000);
    for kb in KBS {
        d.write_memory(kb, "memory-a.html", "s-mem");
    }
    common::poll_until("a memory of each corpus counted", || async {
        (d.memory_count("s-mem").await == 2).then_some(())
    })
    .await;
    let again = common::poll_until("a list that reads only session tables", || async {
        d.drain();
        let count = d.memory_count("s-mem").await;
        let seen: Vec<MessageClass> = d.taps.values().flat_map(|t| t.take()).collect();
        let quiet = seen.iter().all(|c| *c == MessageClass::SessionTables);
        quiet.then_some(count)
    })
    .await;
    assert_eq!(again, 2);

    d.write_memory(KBS[1], "memory-b.html", "s-mem");
    common::poll_until("the new memory counted", || async {
        (d.memory_count("s-mem").await == 3).then_some(())
    })
    .await;
}

/// Live-status asks only the corpora that hold sessions, for the captures and
/// for the root and the name of a session that is running. The rows and their
/// order are those of a daemon that knows of no session and asks every corpus.
#[tokio::test]
async fn live_status_leaves_out_corpora_without_sessions() {
    // "beta", between the two in name order, holds none.
    const ALL: [&str; 3] = ["alpha", "beta", "gamma"];
    let marked = boot_over(&ALL).await;
    let unmarked = boot_over(&ALL).await;

    let now = chrono::Utc::now().timestamp();
    let mut captures: Vec<(&str, SessionRow)> = [
        ("alpha", "s-old", 100),
        // Two of the same age, one per corpus: the corpus order decides.
        ("gamma", "s-tie-g", 80),
        ("alpha", "s-tie-a", 80),
        ("gamma", "s-new", 60),
        // This one runs, and only the last corpus knows it.
        ("gamma", "s-runs", 40),
    ]
    .into_iter()
    .map(|(kb, sid, age)| {
        let row = SessionRow {
            artifact_id: format!("capture-{sid}"),
            session_id: sid.to_string(),
            title: Some(format!("{sid} in {kb}")),
            started_at: now - age,
            ended_at: now - age,
            source_relative: format!("{sid}.html"),
            harness: "omp".to_string(),
            ..Default::default()
        };
        (kb, row)
    })
    .collect();
    let runs = &mut captures.last_mut().unwrap().1;
    runs.root_session_id = Some("s-root".to_string());
    runs.parent_session_id = Some("s-root".to_string());
    for (kb, row) in &captures {
        let name = KbName::new(*kb).unwrap();
        let storage = &marked.handles.kbs[&name].storage;
        storage.sessions_upsert(row.clone()).await.unwrap();
        // Past the storage actor, so no corpus is marked.
        unmarked.db(kb).sessions_upsert(row).unwrap();
    }

    let mut answers = Vec::new();
    for d in [&marked, &unmarked] {
        let beat = reqwest::Client::new()
            .post(format!("http://{}/api/sessions/beat", d.addr))
            .json(&json!({
                "v": 1, "session_id": "s-runs", "harness": "omp", "event": "start",
                "at": chrono::Utc::now().to_rfc3339(),
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(beat.status().as_u16(), 200, "{:?}", beat.text().await);
    }
    for (d, asks_beta) in [(&marked, false), (&unmarked, true)] {
        // Polled, because a task of the daemon's own may ask in the meantime.
        let live = common::poll_until("beta to be asked only when it must", || async {
            d.drain();
            let live = d.get("/api/sessions/live-status").await;
            let beta = d.taps["beta"].take();
            let asked = beta.contains(&MessageClass::SessionTables);
            (asked == asks_beta).then_some(live)
        })
        .await;
        let mut rows = live["sessions"].as_array().unwrap().clone();
        for row in &mut rows {
            let row = row.as_object_mut().unwrap();
            // The two daemons were asked, and beaten, at two moments.
            row.remove("since_secs");
            if row["source"] == "hook" {
                row.remove("since_unix");
            }
        }
        answers.push(rows);
    }
    assert_eq!(answers[0], answers[1]);

    let sids: Vec<&str> = answers[0]
        .iter()
        .map(|r| r["session_id"].as_str().unwrap())
        .collect();
    assert_eq!(sids.len(), captures.len(), "{sids:?}");
    let at = |sid: &str| sids.iter().position(|s| *s == sid).unwrap();
    assert!(at("s-tie-a") < at("s-tie-g"), "{sids:?}");
    let runs = &answers[0][at("s-runs")];
    assert_eq!(runs["source"], "hook", "{runs}");
    assert_eq!(runs["resume"], "omp -r s-root", "{runs}");
    assert_eq!(runs["name"], "s-runs in gamma", "{runs}");
}

/// A capture as the search index holds it, matching "quokka" `times` times.
fn capture_doc(sid: &str, times: usize) -> Doc {
    // The quieter a text, the longer: both lower its place.
    let body = format!("{} {}", "quokka ".repeat(times), "filler ".repeat(40));
    Doc {
        id: format!("capture-{sid}"),
        path: format!("/gone/{sid}.html"),
        title: format!("Talk {sid}"),
        body,
        headings: String::new(),
        code: String::new(),
        prompt: None,
        body_text_excerpt: format!("digest of {sid}"),
        embedding: None,
        kb_category: Some("memory-session".to_string()),
        prompt_size_bytes: 0,
        size_kb: 1,
        js_loc: "none".to_string(),
        css_loc: "none".to_string(),
        svg_count: 0,
        has_svg: false,
        has_form: false,
        has_canvas: false,
        has_animation: false,
        has_details: false,
        has_script: false,
        has_drag: false,
        has_math: false,
        mtime_unix: 1,
        indexed_at_unix: 1,
        created_unix: None,
        table_count: 0,
        code_block_count: 0,
        word_count: 1,
        longread: false,
        tags_csv: String::new(),
        kb_status: None,
        kb_severity: None,
        kb_salience: None,
        kb_decay: None,
        kb_supersedes: None,
        kb_session: None,
        kb_summary: None,
        content_hash: None,
        task_done: None,
        task_total: None,
        kb_memory_type: None,
        kb_source: None,
        kb_author: None,
        kb_source_kb: None,
        kb_source_artifact: None,
        kb_source_anchor: None,
    }
}

impl Daemon {
    /// Captures that a search finds: `(row, how often it says "quokka")`.
    async fn add_captures(&self, captures: Vec<(SessionRow, usize)>) {
        let storage = &self.handles.kbs[&KbName::new(KBS[0]).unwrap()].storage;
        let mut docs = Vec::new();
        for (row, times) in captures {
            docs.push(capture_doc(&row.session_id, times));
            storage.sessions_upsert(row).await.unwrap();
        }
        storage.upsert_docs(docs).await.unwrap();
    }

    /// The sessions `recollect` answers with, best first, and the whole answer.
    async fn recollect(&self, more: &str) -> (Vec<String>, Value) {
        let path = format!("/api/sessions/recollect?q=quokka&limit=30{more}");
        let got = self.get(&path).await;
        let rows = got["sessions"].as_array().unwrap();
        let sid = |r: &Value| r["session_id"].as_str().unwrap().to_string();
        (rows.iter().map(sid).collect(), got)
    }
}

fn capture_row(sid: &str, folder: &str, days_ago: (i64, i64), harness: &str) -> SessionRow {
    let now = chrono::Utc::now().timestamp();
    SessionRow {
        artifact_id: format!("capture-{sid}"),
        session_id: sid.to_string(),
        started_at: now - days_ago.0 * 86_400,
        ended_at: now - days_ago.1 * 86_400,
        source_relative: format!("{sid}.html"),
        cwd: Some(format!("/w/{folder}")),
        project_key: Some(format!("-w-{folder}")),
        project_slug: Some(folder.to_string()),
        harness: harness.to_string(),
        ..Default::default()
    }
}

/// 200 captures of another project, tool, folder and time match the words
/// better. None of them takes a place from the one that is asked for.
#[tokio::test]
async fn recollect_filters_before_it_counts_captures() {
    let d = boot().await;
    let mut captures: Vec<(SessionRow, usize)> = (0..200)
        .map(|i| {
            let sid = format!("s-loud-{i:03}");
            (capture_row(&sid, "kitchen", (90, 80), "claude"), 20)
        })
        .collect();
    captures.push((capture_row("s-right", "garden", (12, 3), "omp"), 1));
    captures.push((capture_row("s-older", "garden", (30, 20), "codex"), 1));
    d.add_captures(captures).await;

    // The fixture is what it says: without a filter the right one is not seen.
    let (all, got) = d.recollect("").await;
    assert_eq!(all.len(), 30, "{got}");
    assert!(all.iter().all(|s| s.starts_with("s-loud")), "{got}");

    for (filter, want) in [
        ("&project=garden", &["s-right", "s-older"][..]),
        ("&folder=garden", &["s-right", "s-older"][..]),
        ("&folder=/w/garden", &["s-right", "s-older"][..]),
        // Begun 12 days ago and used 3 days ago.
        ("&since=week", &["s-right"][..]),
        ("&since=month", &["s-right", "s-older"][..]),
        ("&harness=omp", &["s-right"][..]),
        ("&harness=omp,codex", &["s-right", "s-older"][..]),
        ("&project=garden&harness=codex", &["s-older"][..]),
        ("&project=kitchen&since=week", &[][..]),
    ] {
        let (mut sids, got) = d.recollect(filter).await;
        let mut want = want.to_vec();
        // Which of the two is first is the ranking's business.
        sids.sort();
        want.sort();
        assert_eq!(sids, want, "{filter}: {got}");
        // Every capture these keep was looked at.
        assert!(got.get("more_not_read").is_none(), "{filter}: {got}");
        assert!(got.get("degraded").is_none(), "{filter}: {got}");
    }
    let (sids, got) = d.recollect("&harness=claude").await;
    assert_eq!(sids.len(), 30, "{got}");

    let bad = format!("http://{}/api/sessions/recollect?q=x&harness=cla", d.addr);
    assert_eq!(reqwest::get(bad).await.unwrap().status().as_u16(), 400);
}

/// The helpers of one session match best and are more than one reading of the
/// corpus holds. They are one conversation, so the search goes on to the others.
#[tokio::test]
async fn recollect_counts_conversations_and_not_helpers() {
    let d = boot().await;
    let mut captures: Vec<(SessionRow, usize)> = (0..100)
        .map(|i| {
            let mut row = capture_row(&format!("s-kid-{i:03}"), "garden", (2, 1), "omp");
            row.root_session_id = Some("s-boss".to_string());
            row.parent_session_id = Some("s-boss".to_string());
            (row, 20)
        })
        .collect();
    captures.push((capture_row("s-boss", "garden", (2, 1), "omp"), 1));
    captures.push((capture_row("s-right", "garden", (2, 1), "claude"), 1));
    d.add_captures(captures).await;

    for filter in ["", "&project=garden"] {
        let (sids, got) = d.recollect(filter).await;
        assert_eq!(sids, ["s-boss", "s-right"], "{filter}: {got}");
        assert!(got.get("more_not_read").is_none(), "{filter}: {got}");
    }
    let (sids, got) = d.recollect("&tree=flat").await;
    assert_eq!(sids.len(), 30, "{got}");
    assert!(sids.iter().all(|s| s.starts_with("s-kid")), "{got}");
}

/// The parts of one long conversation match best and are more than one reading
/// of the corpus holds. They are one conversation for the search in the words.
#[tokio::test]
async fn sessions_find_counts_conversations_and_not_parts() {
    let d = boot().await;
    let mut captures: Vec<(SessionRow, usize)> = (2..102)
        .map(|i| {
            let mut row = capture_row(&format!("s-long-p{i:03}"), "garden", (2, 1), "omp");
            row.segment_of = Some("s-long".to_string());
            row.segment_idx = Some(i);
            (row, 20)
        })
        .collect();
    captures.push((capture_row("s-long", "garden", (2, 1), "omp"), 20));
    captures.push((capture_row("s-right", "garden", (2, 1), "claude"), 1));
    d.add_captures(captures).await;

    let asked = reqwest::Client::new()
        .post(format!("http://{}/api/sessions/find", d.addr))
        .json(&json!({"text": "quokka"}));
    let got: Value = asked.send().await.unwrap().json().await.unwrap();
    // The fixture has rows and no files, so both are named as not read.
    let unread = got["unread"].as_array().unwrap();
    let mut sids: Vec<&str> = unread
        .iter()
        .map(|s| s["session_id"].as_str().unwrap())
        .collect();
    sids.sort();
    assert_eq!(sids, ["s-long", "s-right"], "{got}");
    assert_eq!(got["partial"], true, "{got}");
    // Nor is a part of either named a second time.
    assert!(got["about"].as_array().unwrap().is_empty(), "{got}");
}

/// More helpers of one session match than are read at most. The answer has
/// that session and says that not everything was looked at.
#[tokio::test]
async fn recollect_says_when_captures_were_left_unread() {
    let d = boot().await;
    let mut captures: Vec<(SessionRow, usize)> = (0..1_000)
        .map(|i| {
            let mut row = capture_row(&format!("s-kid-{i:04}"), "garden", (2, 1), "omp");
            row.root_session_id = Some("s-boss".to_string());
            (row, 20)
        })
        .collect();
    captures.push((capture_row("s-boss", "garden", (2, 1), "omp"), 1));
    captures.push((capture_row("s-right", "kitchen", (2, 1), "claude"), 1));
    d.add_captures(captures).await;

    let (sids, got) = d.recollect("").await;
    assert_eq!(sids, ["s-boss"], "{got}");
    assert_eq!(got["more_not_read"], true, "{got}");
    // 1,001 captures are too many for a list, so they are checked as they come.
    let (sids, got) = d.recollect("&project=garden").await;
    assert_eq!(sids, ["s-boss"], "{got}");
    assert_eq!(got["more_not_read"], true, "{got}");
    // A filter that leaves them out finds the other one, and all of it.
    let (sids, got) = d.recollect("&harness=claude").await;
    assert_eq!(sids, ["s-right"], "{got}");
    assert!(got.get("more_not_read").is_none(), "{got}");
}
