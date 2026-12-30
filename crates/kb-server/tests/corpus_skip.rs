//! A federated read does no storage work for a corpus that cannot answer it.
//!
//! Recall and default search never return a session transcript, recollect
//! returns nothing else, and a session read only finds rows in a corpus that
//! has captured a session. These tests boot a daemon over several corpora,
//! record every storage message each of them receives (`MessageTap`) and every
//! text the query embedder is asked for, and pin both the work that is left out
//! and that the answers do not change.
//!
//! Own test binary on purpose: it sets process-global env (`KB_EMBEDDER_BIN`,
//! `KB_FAKE_EMBED_LOG`), once and to the same value for every test in it.
#![cfg(unix)]

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ServerSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::storage::actor::{MessageClass, MessageTap};
use kb_core::types::KbName;
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

const SMALL: &str = "bge-small-en-v1.5";
const BASE: &str = "bge-base-en-v1.5";

/// Answers with a unit vector of the asked model's width that turns with the
/// length of the text, so two documents never tie and the vector order does not
/// depend on which was indexed first. Appends `<model> <request line>` to the
/// log.
const FAKE_EMBEDDER: &str = r#"#!/bin/sh
model=bge-small-en-v1.5
prev=
for a in "$@"; do
  [ "$prev" = "--model" ] && model=$a
  prev=$a
done
dim=384
[ "$model" = "bge-base-en-v1.5" ] && dim=768
printf '{"kind":"ready","model":"%s","dim":%s}\n' "$model" "$dim"
while IFS= read -r line; do
  case "$line" in
    *'"kind":"shutdown"'*) exit 0 ;;
    *'"kind":"embed"'*)
      printf '%s %s\n' "$model" "$line" >> "$KB_FAKE_EMBED_LOG"
      rid=$(printf '%s' "$line" | sed 's/.*"req_id":\([0-9][0-9]*\).*/\1/')
      texts=${line#*'"texts":'}
      vec=$(awk -v n="$dim" -v len="${#texts}" 'BEGIN{
        y = len / 100; r = sqrt(1 + y * y)
        printf "[%.6f,%.6f", 1 / r, y / r
        for (i = 2; i < n; i++) printf ",0.0"
        printf "]"
      }')
      printf '{"kind":"embed_ok","req_id":%s,"vectors":[%s]}\n' "$rid" "$vec"
      ;;
  esac
done
"#;

/// Install the fake embedder once per process; returns its log.
fn embed_log() -> &'static PathBuf {
    static LOG: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    &LOG.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-embedder.sh");
        std::fs::write(&script, FAKE_EMBEDDER).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = dir.path().join("embeds.log");
        std::fs::write(&log, "").unwrap();
        std::env::set_var("KB_EMBEDDER_BIN", &script);
        std::env::set_var("KB_FAKE_EMBED_LOG", &log);
        (dir, log)
    })
    .1
}

/// How often `model` was asked to embed exactly `query`.
fn embeds(model: &str, query: &str) -> usize {
    let wanted = format!("[{}]", serde_json::to_string(query).unwrap());
    std::fs::read_to_string(embed_log())
        .unwrap()
        .lines()
        .filter(|l| l.starts_with(model) && l.contains(&wanted))
        .count()
}

struct Corpus {
    name: &'static str,
    memory: bool,
    model: Option<&'static str>,
    files: Vec<(String, String)>,
}

struct Daemon {
    tmp: tempfile::TempDir,
    addr: SocketAddr,
    paths: KbPaths,
    taps: BTreeMap<&'static str, Arc<MessageTap>>,
}

async fn boot(corpora: Vec<Corpus>) -> Daemon {
    embed_log();
    let tmp = tempfile::tempdir().unwrap();
    let daemon_name = format!("skip-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name.clone());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    let mut taps = BTreeMap::new();
    for c in &corpora {
        let dir = tmp.path().join(c.name);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, html) in &c.files {
            let file = dir.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, html).unwrap();
        }
        let kb = KbName::new(c.name).unwrap();
        taps.insert(c.name, MessageTap::attach(&paths.kb_sqlite(&kb)));
        kb_map.insert(
            kb,
            KbSection {
                path: dir,
                skip_patterns: Vec::new(),
                ui: UiSection::default(),
                embedding_model: c.model.map(str::to_string),
                reranker_model: None,
                chunked_embeddings: false,
                graph_boost: None,
                outbound: None,
                atlas: None,
                templates: BTreeMap::new(),
                memory_scope: c.memory.then(|| "global".to_string()),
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
            },
        );
    }
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name),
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
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    let daemon = Daemon {
        tmp,
        addr,
        paths,
        taps,
    };
    common::wait_http_up(addr).await;
    for c in &corpora {
        for (name, html) in &c.files {
            if html.contains(TRANSCRIPT_META) {
                daemon.wait_session(sid_of(name)).await;
            } else {
                daemon.wait_document(c.name, name).await;
            }
        }
    }
    daemon
}

impl Daemon {
    async fn get(&self, path: &str) -> Value {
        let resp = reqwest::Client::new()
            .get(format!("http://{}{path}", self.addr))
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let body: Value = resp.json().await.unwrap();
        assert!(status.is_success(), "GET {path}: {status} {body}");
        body
    }

    async fn wait_session(&self, sid: &str) {
        let url = format!("http://{}/api/sessions/{sid}", self.addr);
        common::poll_until(&format!("session {sid} indexed"), || async {
            let resp = reqwest::get(&url).await.unwrap();
            resp.status().is_success().then_some(())
        })
        .await;
    }

    async fn wait_document(&self, kb: &str, file: &str) {
        let path = format!("/api/kb/{kb}/docs?limit=200");
        common::poll_until(&format!("{file} indexed in {kb}"), || async {
            let docs = self.get(&path).await;
            docs.as_array()
                .unwrap()
                .iter()
                .any(|d| d["path"].as_str().is_some_and(|p| p.ends_with(file)))
                .then_some(())
        })
        .await;
    }

    /// Ask for `path` and read the whole answer, whatever it is made of.
    async fn fetch(&self, path: &str) {
        let resp = reqwest::get(format!("http://{}{path}", self.addr))
            .await
            .unwrap();
        assert!(resp.status().is_success(), "GET {path}: {}", resp.status());
        resp.bytes().await.unwrap();
    }

    /// Write a page about `word` into `kb`, wait until search finds it and
    /// until indexing is quiet. A docs listing would do for the waiting too,
    /// but it fills the gallery memo, and this leaves it out of date.
    async fn add_page(&self, kb: &str, file: &str, word: &str) {
        let (name, html) = page(file, word, &format!("a page about the {word}"));
        std::fs::write(self.tmp.path().join(kb).join(name), html).unwrap();
        let query = format!("/api/search?q={word}&kb={kb}&mode=keyword");
        common::poll_until(&format!("{file} to be found"), || async {
            let got = self.get(&query).await;
            let hits = got["hits"].as_array().unwrap();
            (!hits.is_empty()).then_some(())
        })
        .await;
        self.settle().await;
    }

    fn drain(&self) {
        for tap in self.taps.values() {
            tap.take();
        }
    }

    /// The messages of `class` that `kb` received since its last count or the
    /// last drain. Empties its tap.
    fn count(&self, kb: &str, class: MessageClass) -> usize {
        self.taps[kb].take().iter().filter(|c| **c == class).count()
    }

    /// Wait until every corpus has its search index built, so scores no longer
    /// move, and until indexing stops moving the index generation, so no corpus
    /// has to read its row kinds again. Leaves the taps empty.
    async fn settle(&self) {
        common::poll_until("the search indexes to be built", || async {
            let built = self.taps.values().all(|t| t.index_updates() > 0);
            built.then_some(())
        })
        .await;
        common::poll_until("row kinds to be settled", || async {
            for _ in 0..2 {
                self.drain();
                self.get("/api/memory/recall?q=settleprobe").await;
                self.get("/api/sessions/recollect?q=settleprobe").await;
                self.get("/api/search?q=settleprobe&scope=all").await;
            }
            let quiet = self
                .taps
                .values()
                .all(|t| !t.take().contains(&MessageClass::RowKinds));
            quiet.then_some(())
        })
        .await;
    }
}

const TRANSCRIPT_META: &str = r#"content="memory-session""#;

fn sid_of(file_name: &str) -> &str {
    file_name
        .strip_prefix("session-20260601T100000Z-")
        .and_then(|s| s.strip_suffix(".html"))
        .expect("a transcript file name")
}

/// A capture whose prompts are `prompts`, as `(file name, html)`.
fn transcript(sid: &str, prompts: &[&str]) -> (String, String) {
    let mut jsonl = String::new();
    for (i, prompt) in prompts.iter().enumerate() {
        let user = serde_json::json!({
            "type": "user", "sessionId": sid, "promptSource": "typed",
            "uuid": format!("{:08x}-0000-4000-8000-000000000000", i * 2 + 1),
            "timestamp": format!("2026-06-01T10:{i:02}:00Z"),
            "message": {"role": "user", "content": prompt},
        });
        let assistant = serde_json::json!({
            "type": "assistant", "sessionId": sid,
            "uuid": format!("{:08x}-0000-4000-8000-000000000000", i * 2 + 2),
            "timestamp": format!("2026-06-01T10:{i:02}:30Z"),
            "message": {"role": "assistant", "content": [{"type": "text", "text": "done"}]},
        });
        jsonl.push_str(&format!("{user}\n{assistant}\n"));
    }
    let escaped = jsonl
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Session transcript {sid}</title>\
         <meta name=\"kb-category\" {TRANSCRIPT_META}>\
         <meta name=\"kb-session\" content=\"{sid}\"></head><body>\
         <h1>Session transcript {sid}</h1><pre>{escaped}</pre></body></html>"
    );
    (format!("session-20260601T100000Z-{sid}.html"), html)
}

/// A memory created in the future, so its age (and with it every factor of its
/// score) is the same in two requests.
fn memory(file: &str, title: &str, salience: &str, body: &str) -> (String, String) {
    let html = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <meta name=\"kb-category\" content=\"memory-user\">\
         <meta name=\"kb-created\" content=\"4102444800\">\
         <meta name=\"kb-salience\" content=\"{salience}\"></head>\
         <body><h1>{title}</h1><p>{body}</p></body></html>"
    );
    (file.to_string(), html)
}

fn page(file: &str, title: &str, body: &str) -> (String, String) {
    let html = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title></head>\
         <body><h1>{title}</h1><p>{body}</p></body></html>"
    );
    (file.to_string(), html)
}

fn docs_corpus() -> Corpus {
    Corpus {
        name: "docs",
        memory: false,
        model: Some(SMALL),
        files: vec![
            page("trail.html", "Quokka trail", "the quokka trail runs north"),
            page("map.html", "Trail map", "a map that shows the quokka den"),
        ],
    }
}

fn memory_corpus() -> Corpus {
    Corpus {
        name: "mem",
        memory: true,
        model: Some(SMALL),
        files: vec![
            memory("a.html", "Quokka diet", "0.9", "a quokka eats leaves"),
            memory("b.html", "Quokka den", "0.7", "the quokka den faces east"),
            memory("c.html", "Wombat den", "0.8", "a wombat den near a quokka"),
        ],
    }
}

/// Transcripts only, scoped as a memory corpus as the deploy runbook says, and
/// on a model no other corpus uses.
fn sessions_corpus() -> Corpus {
    Corpus {
        name: "sessions",
        memory: true,
        model: Some(BASE),
        files: vec![
            transcript("s-quokka-1", &["track the quokka", "quokka quokka again"]),
            transcript("s-quokka-2", &["where does the quokka sleep"]),
        ],
    }
}

/// Drop what names the run rather than the answer.
fn stable(mut v: Value) -> Value {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(m) => {
                for key in ["ms", "embed_ms", "cache_hit", "path"] {
                    m.remove(key);
                }
                m.values_mut().for_each(strip);
            }
            Value::Array(a) => a.iter_mut().for_each(strip),
            _ => {}
        }
    }
    strip(&mut v);
    v
}

fn ids(rows: &Value, key: &str) -> Vec<String> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|r| r[key].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn recall_and_default_search_leave_a_transcript_only_corpus_alone() {
    let with = boot(vec![docs_corpus(), memory_corpus(), sessions_corpus()]).await;
    let without = boot(vec![docs_corpus(), memory_corpus()]).await;
    with.settle().await;
    without.settle().await;

    for path in [
        "/api/memory/recall?q=quokka%20den&limit=10",
        "/api/memory/recall?q=&limit=10",
        "/api/memory/recall?q=quokka&scope=global&with_weekly=true",
        "/api/search?q=quokka%20den&scope=all",
        "/api/search?q=quokka%20den&scope=all&mode=keyword",
        "/api/search?q=quokka%20den&scope=all&mode=semantic&detail=full",
        "/api/search?q=&scope=all",
    ] {
        with.drain();
        let got = with.get(path).await;
        let seen = with.taps["sessions"].take();
        for class in [
            MessageClass::Ranked,
            MessageClass::RankedSupport,
            MessageClass::Listing,
            MessageClass::RowKinds,
        ] {
            assert!(!seen.contains(&class), "{path}: sessions got {seen:?}");
        }
        assert!(got.get("degraded").is_none(), "a skip is no failure: {got}");
        assert!(!got["hits"].as_array().unwrap().is_empty(), "{path}: {got}");
        // `mtime_unix` and friends name the fixture files, not the answer.
        let clean = |v: Value| {
            let mut v = stable(v);
            for hit in v["hits"].as_array_mut().unwrap() {
                for key in ["mtime_unix", "indexed_at_unix", "created_unix"] {
                    hit.as_object_mut().unwrap().remove(key);
                }
                // A doc's tags include its folder names, and each daemon has
                // a temp folder of its own.
                if let Some(tags) = hit.get_mut("tags").and_then(Value::as_array_mut) {
                    tags.retain(|t| !t.as_str().is_some_and(|t| t.starts_with("tmp")));
                }
            }
            v
        };
        // The two browse/timeline paths order by when a file was written or
        // indexed, which the two daemons do not share; the rest is exact.
        if path.contains("q=&") {
            let sorted = |v: &Value| {
                let mut hits = ids(&v["hits"], "id");
                hits.sort();
                hits
            };
            assert_eq!(sorted(&got), sorted(&without.get(path).await), "{path}");
        } else {
            assert_eq!(clean(got), clean(without.get(path).await), "{path}");
        }
    }
    assert_eq!(embeds(BASE, "quokka den"), 0, "no vector for a skipped kb");

    // The opt-in turns the skip around: only transcripts may answer.
    with.drain();
    let asked = "/api/search?q=quokka&scope=all&category=memory-session";
    let got = with.get(asked).await;
    assert_eq!(got["hits"].as_array().unwrap().len(), 2, "{got}");
    assert_eq!(with.count("docs", MessageClass::Ranked), 0);
    assert_eq!(with.count("mem", MessageClass::Ranked), 0);
}

#[tokio::test]
async fn recollect_asks_only_corpora_with_transcripts() {
    let d = boot(vec![docs_corpus(), memory_corpus(), sessions_corpus()]).await;
    d.settle().await;
    let got = d
        .get("/api/sessions/recollect?q=quokka%20recollected")
        .await;
    let mut sids = ids(&got["sessions"], "session_id");
    sids.sort();
    assert_eq!(sids, ["s-quokka-1", "s-quokka-2"], "{got}");
    assert!(got.get("degraded").is_none(), "{got}");
    for kb in ["docs", "mem"] {
        // Both may be the daemon's own housekeeping.
        let mut seen = d.taps[kb].take();
        seen.retain(|c| !matches!(c, MessageClass::Other | MessageClass::Upkeep));
        assert!(seen.is_empty(), "{kb} cannot answer: {seen:?}");
    }
    assert_eq!(d.count("sessions", MessageClass::Ranked), 1);
    assert_eq!(embeds(SMALL, "quokka recollected"), 0);
    assert_eq!(embeds(BASE, "quokka recollected"), 1);
}

/// 25 transcripts outrank the one memory, more than recall fetches per corpus,
/// so it is only found when they are filtered out before the limit.
#[tokio::test]
async fn a_mixed_corpus_answers_both_kinds_of_read() {
    let mut files: Vec<(String, String)> = (0..25)
        .map(|i| transcript(&format!("s-mix-{i:02}"), &["numbat numbat numbat"]))
        .collect();
    files.push(memory(
        "fact.html",
        "Field log",
        "0.8",
        "after a long wet winter the rangers finally wrote down where a numbat was seen",
    ));
    let d = boot(vec![Corpus {
        name: "mixed",
        memory: true,
        model: None,
        files,
    }])
    .await;
    for path in [
        "/api/memory/recall?q=numbat&limit=5",
        "/api/memory/recall?q=&limit=5",
        "/api/search?q=numbat&scope=all&mode=keyword&limit=5",
    ] {
        let got = d.get(path).await;
        assert_eq!(ids(&got["hits"], "title"), ["Field log"], "{path}: {got}");
    }
    let got = d.get("/api/sessions/recollect?q=numbat&limit=30").await;
    assert_eq!(got["sessions"].as_array().unwrap().len(), 25, "{got}");
}

#[tokio::test]
async fn the_first_document_of_a_transcript_only_corpus_is_recalled() {
    // Not called `sessions`: that corpus takes no part in recall at all.
    let mut corpus = sessions_corpus();
    corpus.name = "log";
    let d = boot(vec![corpus]).await;
    d.settle().await;
    let before = d.get("/api/memory/recall?q=quokka").await;
    assert_eq!(before["hits"], serde_json::json!([]));

    let (name, html) = memory("late.html", "Late quokka", "0.9", "a quokka came late");
    std::fs::write(d.tmp.path().join("log").join(name), html).unwrap();
    let hits = common::poll_until("the new memory to be recalled", || async {
        let got = d.get("/api/memory/recall?q=quokka").await;
        let hits = ids(&got["hits"], "title");
        (!hits.is_empty()).then_some(hits)
    })
    .await;
    assert_eq!(hits, ["Late quokka"], "and none of the transcripts");
}

#[tokio::test]
async fn session_reads_ask_only_corpora_that_captured_a_session() {
    let d = boot(vec![docs_corpus(), memory_corpus(), sessions_corpus()]).await;
    d.settle().await;
    let docs = d.get("/api/kb/docs/docs?limit=10").await;
    let doc = ids(&docs, "id").remove(0);
    let artifact_sessions = format!("/api/artifacts/docs/{doc}/sessions");
    let paths = [
        "/api/sessions/s-quokka-1/card",
        "/api/sessions/s-quokka-1/children",
        "/api/sessions/s-quokka-1/view",
        "/api/sessions/s-quokka-1",
        "/api/sessions?limit=10",
        "/api/why?path=src/none.rs",
        artifact_sessions.as_str(),
    ];
    for path in paths {
        d.drain();
        d.get(path).await;
        for kb in ["docs", "mem"] {
            let asked = d.count(kb, MessageClass::SessionTables);
            assert_eq!(asked, 0, "{path}: {kb} has no session");
        }
        let asked = d.count("sessions", MessageClass::SessionTables);
        assert!(asked > 0, "{path}: the sessions corpus answers");
    }

    // A first capture makes its corpus one of them, without a restart.
    let (name, html) = transcript("s-late", &["a capture in the memory corpus"]);
    std::fs::write(d.tmp.path().join("mem").join(name), html).unwrap();
    d.wait_session("s-late").await;
    let card = d.get("/api/sessions/s-late/card").await;
    assert_eq!(card["kb"], "mem", "{card}");
    // And the sessions captured elsewhere still resolve.
    let card = d.get("/api/sessions/s-quokka-1/card").await;
    assert_eq!(card["kb"], "sessions", "{card}");
}

/// The card reads each session table a fixed number of times.
#[tokio::test]
async fn the_card_repeats_no_session_read() {
    let d = boot(vec![docs_corpus(), sessions_corpus()]).await;
    d.settle().await;
    // Session row, chain, children total, children page, research, files
    // (comments lane), plus the four lanes that read the session's own corpus:
    // files, decisions, commits, recalls. The links are kept for some seconds:
    // the card that has to read them again asks more, the next one does not.
    common::poll_until("a card that asks ten times", || async {
        d.drain();
        d.get("/api/sessions/s-quokka-1/card").await;
        (d.count("sessions", MessageClass::SessionTables) == 10).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_view_cache_hit_asks_no_corpus() {
    let d = boot(vec![docs_corpus(), sessions_corpus()]).await;
    let path = "/api/sessions/s-quokka-1/view?turns=all";
    let first = d.get(path).await;
    let turns = first["turns_total"].as_u64().unwrap();
    assert!(turns > 0, "{first}");
    // Indexing the fixtures may still be writing session rows.
    let hit = common::poll_until("a view answered from memory", || async {
        d.drain();
        let got = d.get(path).await;
        let asked: usize = ["docs", "sessions"]
            .into_iter()
            .map(|kb| d.count(kb, MessageClass::SessionTables))
            .sum();
        (asked == 0).then_some(got)
    })
    .await;
    assert_eq!(hit, first, "the same body as the read that built it");

    // A re-capture of the session is served as soon as it is indexed.
    let prompts = ["track the quokka", "quokka quokka again", "one more prompt"];
    let (name, html) = transcript("s-quokka-1", &prompts);
    std::fs::write(d.tmp.path().join("sessions").join(name), html).unwrap();
    common::poll_until("the re-captured view", || async {
        let now = d.get(path).await["turns_total"].as_u64().unwrap();
        (now > turns).then_some(())
    })
    .await;
}

#[tokio::test]
async fn the_context_pack_embeds_once_per_model_and_matches_its_lanes() {
    let d = boot(vec![docs_corpus(), memory_corpus(), sessions_corpus()]).await;
    d.settle().await;
    let q = "quokka den packed";
    let url = "/api/context?q=quokka%20den%20packed";
    let pack = d.get(url).await;
    assert_eq!(embeds(SMALL, q), 1, "docs and mem share one vector");
    assert_eq!(embeds(BASE, q), 1);
    assert_eq!(d.count("mem", MessageClass::Ranked), 1);
    assert_eq!(d.count("docs", MessageClass::Ranked), 1);
    assert_eq!(d.count("sessions", MessageClass::Ranked), 1);
    assert_eq!(stable(d.get(url).await), stable(pack.clone()));

    // Each lane holds what its own route answers.
    let recall = "/api/memory/recall?q=quokka%20den%20packed&limit=10";
    let recall = d.get(recall).await;
    let recollect = "/api/sessions/recollect?q=quokka%20den%20packed&limit=12";
    let recollect = d.get(recollect).await;
    assert_eq!(ids(&pack["memories"], "id"), ids(&recall["hits"], "id"));
    for key in ["score", "rank", "relevance_factor"] {
        let of = |v: &Value| -> Vec<Value> {
            let rows = v.as_array().unwrap();
            rows.iter().map(|r| r[key].clone()).collect()
        };
        assert_eq!(of(&pack["memories"]), of(&recall["hits"]), "{key}");
    }
    assert_eq!(
        ids(&pack["sessions"], "session_id"),
        ids(&recollect["sessions"], "session_id")
    );
    assert_eq!(pack["artifacts_matched"], 2, "{pack}");
    assert!(pack.get("degraded").is_none(), "{pack}");
}

/// Requests that find the gallery memo out of date together share one scan,
/// and a write between two requests is seen by the second.
#[tokio::test]
async fn concurrent_gallery_misses_share_one_listing() {
    let d = boot(vec![docs_corpus()]).await;
    d.add_page("docs", "numbat.html", "numbat").await;
    let url = "/api/kb/docs/docs?limit=10";
    d.drain();
    let answers = futures::future::join_all((0..5).map(|_| d.get(url))).await;
    assert_eq!(d.count("docs", MessageClass::Listing), 1);
    for answer in &answers {
        assert_eq!(answer, &answers[0]);
    }
    assert_eq!(ids(&answers[0], "title").len(), 3, "{}", answers[0]);

    d.add_page("docs", "wombat.html", "wombat").await;
    let titles = ids(&d.get(url).await, "title");
    assert_eq!(titles.len(), 4, "{titles:?}");
    assert!(titles.contains(&"wombat".to_string()), "{titles:?}");
}

/// Every route that reads all rows of a corpus reads the shared ones. The
/// sessions corpus holds nothing for any of them, so its rows are never
/// loaded at all.
#[tokio::test]
async fn whole_corpus_reads_use_the_shared_rows() {
    let d = boot(vec![docs_corpus(), memory_corpus(), sessions_corpus()]).await;
    d.settle().await;
    d.fetch("/api/kb/docs/docs?limit=10").await;
    d.fetch("/api/kb/mem/docs?limit=10").await;
    for path in [
        "/api/search?q=&scope=all",
        "/api/search?q=&kb=docs",
        "/api/memory/census?kb=mem",
        "/api/memory/dupes",
        "/api/memory/triage",
        "/api/kb/mem/echoes",
        "/api/kb/docs/download",
        "/api/desk",
    ] {
        d.drain();
        d.fetch(path).await;
        for kb in ["docs", "mem", "sessions"] {
            let listings = d.count(kb, MessageClass::Listing);
            assert_eq!(listings, 0, "{path} listed {kb}");
        }
    }
}

/// The hygiene reports compare memories. A corpus of transcripts has none, so
/// it is not asked, and the reports do not change; nor do they when a
/// transcript lands in the memory corpus itself.
#[tokio::test]
async fn dupes_and_triage_leave_transcripts_alone() {
    let with = boot(vec![docs_corpus(), memory_corpus(), sessions_corpus()]).await;
    let without = boot(vec![docs_corpus(), memory_corpus()]).await;
    with.settle().await;
    without.settle().await;

    let paths = [
        "/api/memory/dupes",
        "/api/memory/dupes?threshold=0.5&limit=2",
        "/api/memory/dupes?kb=mem",
        "/api/memory/triage",
    ];
    let mut before = Vec::new();
    for path in paths {
        with.drain();
        let got = with.get(path).await;
        let seen = with.taps["sessions"].take();
        for class in [
            MessageClass::Listing,
            MessageClass::RankedSupport,
            MessageClass::RowKinds,
        ] {
            assert!(!seen.contains(&class), "{path}: sessions got {seen:?}");
        }
        assert_eq!(got["scanned"], 3, "{path}: {got}");
        assert_eq!(got, without.get(path).await, "{path}");
        before.push(got);
    }
    // The fixture has something to report: the bodies are of similar length,
    // so their vectors are close.
    assert_eq!(before[0]["pairs"].as_array().unwrap().len(), 3);
    assert_eq!(before[1]["pairs"].as_array().unwrap().len(), 2);
    assert!(!before[3]["items"].as_array().unwrap().is_empty());

    let none = with.get("/api/memory/dupes?kb=sessions").await;
    assert_eq!(none["pairs"], serde_json::json!([]));
    assert_eq!(none["scanned"], 0);

    let (name, html) = transcript("s-late", &["a capture in the memory corpus"]);
    std::fs::write(with.tmp.path().join("mem").join(name), html).unwrap();
    with.wait_session("s-late").await;
    for (path, before) in paths.into_iter().zip(before) {
        assert_eq!(with.get(path).await, before, "{path}");
    }
}

/// The Desk reads the rows of its own folder, not the corpus.
#[tokio::test]
async fn the_desk_reads_only_its_folder() {
    let (plan, html) = page("handoff/plan.html", "The plan", "what to do next");
    let head = r#"<meta name="kb-session" content="s-desk"></head>"#;
    let d = boot(vec![Corpus {
        name: "docs",
        memory: false,
        model: None,
        files: vec![
            (plan, html.replace("</head>", head)),
            page("handoff_x/other.html", "A sibling", "same first letters"),
            page("notes/handoff/deep.html", "A deeper one", "same name"),
        ],
    }])
    .await;
    d.add_page("docs", "late.html", "numbat").await;
    d.drain();
    let desk = d.get("/api/desk").await;
    assert_eq!(d.count("docs", MessageClass::Listing), 0);
    assert_eq!(
        ids(&desk["items"], "source_relative"),
        ["handoff/plan.html"],
        "{desk}"
    );
    let item = &desk["items"][0];
    assert_eq!(item["title"], "The plan");
    assert_eq!(item["session_id"], "s-desk");
    assert_eq!(item["read_state"], "never-opened");
    assert!(item["updated_unix"].as_i64().unwrap() > 0, "{item}");
    assert_eq!(desk["attention"], 1);
}

/// `session_residue` counts the memories kept from a document's birth session:
/// each one, once, in every memory corpus, and never the transcript itself.
#[tokio::test]
async fn residue_counts_memories_and_not_the_transcript() {
    let born = |(file, html): (String, String), sid: &str| {
        let head = format!(r#"<meta name="kb-session" content="{sid}"></head>"#);
        (file, html.replace("</head>", &head))
    };
    let mut docs = docs_corpus();
    docs.files = vec![
        born(page("two.html", "Two kept", "a page"), "s-quokka-1"),
        born(page("none.html", "None kept", "a page"), "s-quokka-2"),
        page("unborn.html", "No session", "a page"),
    ];
    let mut mem = memory_corpus();
    mem.files = vec![
        born(memory("a.html", "One", "0.9", "a fact"), "s-quokka-1"),
        born(memory("b.html", "Two", "0.9", "a fact"), "s-quokka-1"),
    ];
    let d = boot(vec![docs, mem, sessions_corpus()]).await;
    d.settle().await;
    let residue = |rows: &Value| -> Vec<(String, Option<u64>)> {
        let rows = rows.as_array().unwrap().iter();
        rows.map(|r| {
            let title = r["title"].as_str().unwrap().to_string();
            (title, r["session_residue"].as_u64())
        })
        .collect()
    };
    let sorted = residue(&d.get("/api/kb/docs/docs?limit=10&sort=residue").await);
    let want: [(&str, Option<u64>); 3] = [
        ("Two kept", Some(2)),
        ("None kept", None),
        ("No session", None),
    ];
    assert_eq!(sorted, want.map(|(t, n)| (t.to_string(), n)));
    // Any other order shows the same numbers.
    let by_title = residue(&d.get("/api/kb/docs/docs?limit=10&sort=title").await);
    assert_eq!(by_title.len(), 3);
    for row in &sorted {
        assert!(by_title.contains(row), "{row:?} in {by_title:?}");
    }
    // A memory does not count itself.
    let mem = residue(&d.get("/api/kb/mem/docs?limit=10&sort=title").await);
    assert!(mem.iter().all(|(_, n)| *n == Some(1)), "{mem:?}");
}

/// 40 memories that match worse and worse. The one at place 21 is by far the
/// most salient: it is outside the 20 candidates a recall of 5 looks at, and
/// among the first five of a recall of 10, which looks at 40.
fn deep_memory_corpus() -> Corpus {
    let files = (0..40).map(|i| {
        let (title, salience) = match i {
            21 => ("Field ledger", "1.0"),
            _ => ("Field log", "0.2"),
        };
        let body = format!("quokka{}", " leaf".repeat(i));
        memory(&format!("log-{i:02}.html"), title, salience, &body)
    });
    Corpus {
        name: "deep",
        memory: true,
        model: None,
        files: files.collect(),
    }
}

/// The recall lane and the pack each run their own recall, at their own depth,
/// and the query is still embedded once per model for the whole request.
#[tokio::test]
async fn a_turn_recalls_what_the_recall_route_answers() {
    let d = boot(vec![
        docs_corpus(),
        memory_corpus(),
        deep_memory_corpus(),
        sessions_corpus(),
    ])
    .await;
    d.settle().await;
    let titles = |rows: &Value| ids(rows, "title");
    let q = "quokka den turned";
    for scope in ["", "&project=mem"] {
        d.drain();
        let turn = d
            .get(&format!("/api/turn?q=quokka%20den%20turned{scope}"))
            .await;
        for (kb, asked) in [("mem", 2), ("deep", 2), ("docs", 1), ("sessions", 1)] {
            assert_eq!(d.count(kb, MessageClass::Ranked), asked, "{kb} {scope:?}");
        }
        assert_eq!((embeds(SMALL, q), embeds(BASE, q)), (1, 1), "{scope:?}");
        assert!(turn.get("degraded").is_none(), "{turn}");

        let recall = format!("/api/memory/recall?q=quokka%20den%20turned{scope}");
        let five = d.get(&format!("{recall}&limit=5")).await;
        for key in ["kb", "id", "title"] {
            assert_eq!(ids(&turn["recalled"], key), ids(&five["hits"], key));
        }
        // The fixture tells the two depths apart.
        let ledger = "Field ledger".to_string();
        let ten = d.get(&format!("{recall}&limit=10")).await;
        assert!(titles(&ten["hits"])[..5].contains(&ledger), "{ten}");
        assert!(!titles(&turn["recalled"]).contains(&ledger), "{turn}");

        let pack = d.get("/api/context?q=quokka%20den%20turned").await;
        let scent = pack["scent"].as_str().unwrap();
        assert!(!scent.is_empty(), "{pack}");
        assert!(turn["text"].as_str().unwrap().contains(scent), "{turn}");
    }
}

/// The display-only extras of a recall: every field is filled, from one code-ref
/// read per corpus and no ledger read outside the session corpora.
#[tokio::test]
async fn recall_extras_are_batched_and_complete() {
    let mut mem = memory_corpus();
    mem.files = vec![
        memory(
            "a.html",
            "Bilby notes",
            "0.9",
            "a bilby digs, see <code>src/dig.rs:12</code> and <code>src/hole.rs</code>",
        ),
        memory(
            "b.html",
            "Bilby plan",
            "0.7",
            "the bilby plan is in <code>src/plan.rs</code>",
        ),
    ];
    let d = boot(vec![docs_corpus(), mem, sessions_corpus()]).await;
    d.settle().await;
    let path = "/api/memory/recall?q=bilby&with_weekly=true";
    let titled = |body: &Value, title: &str| -> Value {
        let hits = body["hits"].as_array().unwrap();
        let hit = hits.iter().find(|h| h["title"] == title);
        hit.unwrap_or_else(|| panic!("{title} missing: {body}"))
            .clone()
    };
    let notes = titled(&d.get(path).await, "Bilby notes");

    // An open flag and an open drift comment on one of the two hits.
    let kb = KbName::new("mem").unwrap();
    let id = notes["id"].as_str().unwrap();
    let file = d.paths.kb_review_file(&kb, id);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let mut review = kb_core::review::ReviewFile::empty_skeleton(&kb, id, "t");
    for body in ["[kb-flag] disputed", "[kb-drift] src/dig.rs moved"] {
        review.add_comment(kb_core::review::NewComment {
            file: id.to_string(),
            file_label: "main".to_string(),
            anchor: kb_core::review::Anchor::File,
            author: kb_core::review::Author::Claude,
            body: body.to_string(),
            choices: Vec::new(),
            attachments: Vec::new(),
            user: None,
            tags: Vec::new(),
            private: false,
        });
    }
    kb_core::review::save_atomic(&file, &review, None).unwrap();
    // One serve in the ledger, which lives in the sessions corpus.
    d.get("/api/memory/recall?q=bilby&session=s-other").await;

    let body = common::poll_until("the serve to be counted", || async {
        d.drain();
        let body = d.get(path).await;
        (titled(&body, "Bilby notes")["recall_count"] == 1).then_some(body)
    })
    .await;
    let (notes, plan) = (titled(&body, "Bilby notes"), titled(&body, "Bilby plan"));
    assert_eq!(notes["flagged"], true, "{notes}");
    assert_eq!(notes["drift_open"], 1);
    assert!(plan.get("flagged").is_none() && plan.get("drift_open").is_none());
    assert_eq!(
        notes["code_hints"],
        serde_json::json!(["src/dig.rs", "src/hole.rs"])
    );
    assert_eq!(plan["code_hints"], serde_json::json!(["src/plan.rs"]));
    let weekly = notes["recall_weekly"].as_array().unwrap();
    assert_eq!(weekly.iter().filter_map(Value::as_u64).sum::<u64>(), 1);

    let mem = d.taps["mem"].take();
    let of = |class| mem.iter().filter(|c| **c == class).count();
    assert_eq!(of(MessageClass::CodeRefs), 1, "one batch for both hits");
    assert_eq!(of(MessageClass::SessionTables), 0);
    // Counts and the weekly histogram, for the one corpus the hits came from.
    assert_eq!(d.count("sessions", MessageClass::SessionTables), 2);
}

/// A capture of session `sid` in which `memory` was injected `n` times, just
/// now, and no later turn names it.
fn recall_capture(sid: &str, id: &str, n: u32) -> (String, String) {
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let hits = format!("\n- Bilby notes  [mem]  (id {id})").repeat(n as usize);
    let injection = serde_json::json!({
        "type": "attachment", "sessionId": sid, "timestamp": at,
        "uuid": "20000001-0000-4000-8000-000000000001",
        "attachment": {
            "type": "hook_additional_context",
            "content": [format!("Relevant memories from kb:{hits}")],
        },
    });
    let user = serde_json::json!({
        "type": "user", "sessionId": sid, "promptSource": "typed", "timestamp": at,
        "uuid": "20000001-0000-4000-8000-000000000002",
        "message": {"role": "user", "content": "go on"},
    });
    let (file, html) = transcript(sid, &[]);
    let body = format!("{user}\n{injection}\n")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    (
        file,
        html.replace("<pre></pre>", &format!("<pre>{body}</pre>")),
    )
}

/// Serves that no capture ever examined do not list a memory; the same number
/// of captured, unreferenced recalls does.
#[tokio::test]
async fn triage_lists_a_memory_recalled_often_and_never_referenced() {
    let min = kb_core::triage::NEVER_USED_MIN_RECALLS;
    let mut mem = memory_corpus();
    let (file, html) = memory("a.html", "Bilby notes", "0.5", "a bilby digs");
    mem.files = vec![(file, html.replace("4102444800", "1600000000"))];
    let d = boot(vec![mem, sessions_corpus()]).await;
    d.settle().await;
    for n in 0..min {
        d.get(&format!("/api/memory/recall?q=bilby&session=s-{n}"))
            .await;
    }
    let id = common::poll_until("every serve to be counted", || async {
        d.drain();
        let got = d.get("/api/memory/recall?q=bilby").await;
        let hit = got["hits"][0].clone();
        (hit["recall_count"].as_u64() >= Some(u64::from(min)))
            .then(|| hit["id"].as_str().unwrap().to_string())
    })
    .await;
    let never_used = |body: &Value| {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["reason_kind"] == "recalled_never_used")
            .cloned()
    };
    let body = d.get("/api/memory/triage").await;
    assert!(never_used(&body).is_none(), "{body}");

    let (file, html) = recall_capture("s-bilby", &id, min);
    std::fs::write(d.tmp.path().join("sessions").join(file), html).unwrap();
    d.wait_session("s-bilby").await;
    let item = common::poll_until("the captured recalls to be counted", || async {
        d.drain();
        never_used(&d.get("/api/memory/triage").await)
    })
    .await;
    assert_eq!(item["title"], "Bilby notes", "{item}");
    assert_eq!(item["recall_count"], min, "{item}");
    assert_eq!(item["salience"], 0.5, "{item}");
    assert!(item["floor"].is_number(), "{item}");
}

/// A memory written at `created`, given only to the corpora in `links`.
fn linked_memory(file: &str, created: i64, links: &str, body: &str) -> (String, String) {
    let (file, html) = memory(file, "Rebase before merging", "0.6", body);
    let links = format!("<meta name=\"kb-linked-kbs\" content=\"{links}\"></head>");
    let html = html
        .replace("4102444800", &created.to_string())
        .replace("</head>", &links);
    (file, html)
}

/// Two copies of one memory are one item, on the older copy, with what the
/// newer one needs before the older can go. Doing that empties the queue, and
/// no project has lost the memory.
#[tokio::test]
async fn a_pair_of_doubles_is_one_item_and_forgetting_it_loses_no_project() {
    let named = |name| Corpus {
        name,
        memory: false,
        model: None,
        files: vec![page("p.html", "A page", "text")],
    };
    let mem = Corpus {
        name: "mem",
        memory: true,
        model: Some(SMALL),
        files: vec![
            linked_memory("old.html", 1_600_000_000, "alpha", "rebase it before"),
            linked_memory("new.html", 1_700_000_000, "beta", "rebase it before."),
        ],
    };
    let d = boot(vec![named("alpha"), named("beta"), mem]).await;
    d.settle().await;
    let url = "/api/memory/triage?reasons=duplicate";
    let got = common::poll_until("the pair, with its links", || async {
        let got = d.get(url).await;
        got["items"][0]["other_links"].is_object().then_some(got)
    })
    .await;
    assert_eq!(got["total"], 1, "{got}");
    assert_eq!(got["items"].as_array().unwrap().len(), 1, "{got}");
    let item = &got["items"][0];
    assert_eq!(item["source_relative"], "old.html", "{item}");
    assert_eq!(
        item["copy"]["reach"]["projects"],
        serde_json::json!(["alpha"])
    );
    assert_eq!(item["other"]["source_relative"], "new.html", "{item}");
    assert_eq!(
        item["other"]["reach"]["projects"],
        serde_json::json!(["beta"])
    );
    assert_eq!(
        item["other_links"],
        serde_json::json!({"global": false, "linked_kbs": ["alpha", "beta"]})
    );
    assert!(item.get("lost").is_none(), "{item}");
    // No other reason holds for either, so nothing else is listed at all.
    let flagged = d.get("/api/memory/triage?reasons=flagged").await;
    assert_eq!(flagged["total"], 0, "{flagged}");

    let (old, new) = (&item["id"], &item["other"]["id"]);
    let base = format!("http://{}/api/kb/mem", d.addr);
    let client = reqwest::Client::new();
    let links = format!("{base}/memories/{}/links", new.as_str().unwrap());
    let sent = client.put(links).json(&item["other_links"]).send().await;
    assert!(sent.unwrap().status().is_success());
    let gone = format!("{base}/artifacts/{}", old.as_str().unwrap());
    let sent = client.delete(gone).send().await.unwrap();
    assert!(sent.status().is_success());
    common::poll_until("the pair to be settled", || async {
        (d.get(url).await["total"] == 0).then_some(())
    })
    .await;
    for project in ["alpha", "beta"] {
        let path = format!("/api/memory/recall?sort=newest&for_kb={project}");
        let list = d.get(&path).await;
        assert_eq!(
            ids(&list["hits"], "source_relative"),
            ["new.html"],
            "{project}"
        );
    }

    let unknown = format!("http://{}/api/memory/triage?reasons=boring", d.addr);
    assert_eq!(reqwest::get(unknown).await.unwrap().status(), 400);
}
