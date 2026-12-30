//! KEPTREPL: a search that asks for memories by kind (`holds=memory`) shows
//! what holds now. A forgotten memory is gone, and a replaced one stands last
//! and names the memory in its place, also when that one is in another corpus.
//! A search that does not ask for the kind is unchanged.
//! Keyword mode, no embedder: every memory is plain synthetic text.

mod common;

use kb_core::config::{DefaultsSection, KbConfig, KbSection};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::{Duration, SystemTime};

const ASK: &str = "/api/search?scope=all&mode=keyword&holds=memory";

fn id_of(rel: &str) -> String {
    kb_core::ids::ArtifactId::from_path(rel).to_string()
}

fn memory(title: &str, metas: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <meta name=\"kb-category\" content=\"memory-user\">{metas}</head>\
         <body><h1>{title}</h1><p>{body}</p></body></html>"
    )
}

fn supersedes(rel: &str) -> String {
    format!("<meta name=\"kb-supersedes\" content=\"{}\">", id_of(rel))
}

const FORGOTTEN: &str = "<meta name=\"kb-status\" content=\"forgotten\">";

struct Corpus {
    name: &'static str,
    scope: Option<&'static str>,
    files: Vec<(String, String)>,
}

fn corpus(name: &'static str, scope: Option<&'static str>, files: Vec<(&str, String)>) -> Corpus {
    Corpus {
        name,
        scope,
        files: files
            .into_iter()
            .map(|(rel, html)| (rel.to_string(), html))
            .collect(),
    }
}

struct Daemon {
    _tmp: tempfile::TempDir,
    addr: SocketAddr,
}

/// The files of a corpus are changed one minute after the other, the last one
/// a minute ago, so the order by date is known.
async fn boot(corpora: Vec<Corpus>) -> Daemon {
    let tmp = tempfile::tempdir().unwrap();
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    for c in &corpora {
        let dir = tmp.path().join(c.name);
        std::fs::create_dir_all(&dir).unwrap();
        for (at, (rel, html)) in c.files.iter().enumerate() {
            let path = dir.join(rel);
            std::fs::write(&path, html).unwrap();
            let age = Duration::from_secs(60 * (c.files.len() - at) as u64);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(SystemTime::now() - age)
                .unwrap();
        }
        kb_map.insert(
            KbName::new(c.name).unwrap(),
            KbSection {
                path: dir,
                skip_patterns: Vec::new(),
                ui: Default::default(),
                embedding_model: None,
                reranker_model: None,
                chunked_embeddings: false,
                graph_boost: None,
                outbound: None,
                atlas: None,
                templates: BTreeMap::new(),
                memory_scope: c.scope.map(str::to_string),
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
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut cfg = KbConfig {
        kb: kb_map,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        ..Default::default()
    };
    cfg.daemon.name = Some(daemon_name.clone());
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    for c in &corpora {
        common::wait_docs_listed(addr, c.name, c.files.len()).await;
    }
    Daemon { _tmp: tmp, addr }
}

impl Daemon {
    async fn get(&self, path: &str) -> Value {
        let resp = reqwest::get(format!("http://{}{path}", self.addr))
            .await
            .unwrap();
        let status = resp.status();
        let body: Value = resp.json().await.unwrap();
        assert_eq!(status, 200, "GET {path}: {body}");
        body
    }
}

/// The titles of the hits, in the order of the answer.
fn titles(body: &Value) -> Vec<&str> {
    let hits = body["hits"].as_array().unwrap();
    hits.iter().map(|h| h["title"].as_str().unwrap()).collect()
}

fn hit<'a>(body: &'a Value, title: &str) -> &'a Value {
    let hits = body["hits"].as_array().unwrap();
    hits.iter()
        .find(|h| h["title"] == title)
        .unwrap_or_else(|| panic!("no hit {title:?}: {body}"))
}

/// Four memories about herons. `Alder` is the best match and the newest file,
/// and `Cedar` of the other corpus has replaced it. `Birch` was forgotten.
async fn herons() -> Daemon {
    boot(vec![
        corpus(
            "docs",
            None,
            vec![(
                "pond.html",
                "<html><head><title>Pond</title></head><body><h1>Pond</h1>\
             <p>a heron stood in the pond</p></body></html>"
                    .to_string(),
            )],
        ),
        corpus(
            "shared",
            Some("global"),
            vec![(
                "cedar.html",
                memory(
                    "Cedar",
                    &supersedes("alder.html"),
                    "since the spring one heron nests by the mill and not at the old weir any more",
                ),
            )],
        ),
        corpus(
            "work",
            Some("project"),
            vec![
                (
                    "dogwood.html",
                    memory(
                        "Dogwood",
                        "",
                        "a heron was seen near the bridge early in the morning",
                    ),
                ),
                (
                    "birch.html",
                    memory("Birch", FORGOTTEN, "heron heron heron"),
                ),
                ("alder.html", memory("Alder", "", "heron heron heron")),
            ],
        ),
    ])
    .await
}

#[tokio::test]
async fn forgotten_memories_are_gone_and_a_replaced_one_is_named_and_last() {
    let d = herons().await;
    let body = d.get(&format!("{ASK}&q=heron")).await;
    let got = titles(&body);
    assert_eq!(got.len(), 3, "the forgotten one is gone: {body}");
    assert!(!got.contains(&"Birch"), "{body}");
    assert_eq!(got[2], "Alder", "the replaced one is last: {body}");
    assert_eq!(
        hit(&body, "Alder")["replaced_by"],
        json!({
            "kb": "shared",
            "id": id_of("cedar.html"),
            "title": "Cedar",
            "source_relative": "cedar.html",
        }),
        "{body}"
    );
    for title in ["Cedar", "Dogwood"] {
        let h = hit(&body, title);
        assert!(h.get("replaced_by").is_none(), "{h}");
        assert_eq!(h["kind"], "memory", "{h}");
    }
    assert!(body.get("degraded").is_none(), "{body}");

    // The successor is named also when its own corpus is not asked.
    let body = d.get(&format!("{ASK}&q=heron&except=shared")).await;
    assert_eq!(titles(&body), ["Dogwood", "Alder"], "{body}");
    assert_eq!(hit(&body, "Alder")["replaced_by"]["title"], "Cedar");
}

/// Plain search keeps finding tombstones, and `status=` still asks for them.
#[tokio::test]
async fn a_search_that_does_not_ask_for_the_kind_is_unchanged() {
    let d = herons().await;
    let body = d.get("/api/search?scope=all&mode=keyword&q=heron").await;
    let mut got = titles(&body);
    got.sort_unstable();
    assert_eq!(
        got,
        ["Alder", "Birch", "Cedar", "Dogwood", "Pond"],
        "{body}"
    );
    let hits = body["hits"].as_array().unwrap();
    assert!(
        hits.iter().all(|h| h.get("replaced_by").is_none()),
        "{body}"
    );
    let body = d.get(&format!("{ASK}&q=heron&status=forgotten")).await;
    assert_eq!(titles(&body), ["Birch"], "{body}");
}

/// Without words the list is by date, and the same two rules hold. An order
/// that was chosen is kept: the mark says enough.
#[tokio::test]
async fn the_list_without_words_follows_the_same_rules() {
    let d = herons().await;
    let body = d.get(&format!("{ASK}&q=&except=shared")).await;
    assert_eq!(titles(&body), ["Dogwood", "Alder"], "{body}");
    assert_eq!(hit(&body, "Alder")["replaced_by"]["title"], "Cedar");
    for q in ["", "heron"] {
        let body = d.get(&format!("{ASK}&q={q}&sort=title&dir=asc")).await;
        assert_eq!(
            titles(&body),
            ["Alder", "Cedar", "Dogwood"],
            "q={q}: {body}"
        );
        assert_eq!(hit(&body, "Alder")["replaced_by"]["title"], "Cedar");
    }
}

/// Leaving out the forgotten reads as deep as any other filter: here the sixty
/// best rows of the corpus were all forgotten.
#[tokio::test]
async fn forgotten_memories_take_no_place_from_the_ones_that_hold() {
    let mut files: Vec<(String, String)> = (0..60)
        .map(|n| {
            (
                format!("old-{n}.html"),
                memory(&format!("Old {n}"), FORGOTTEN, "heron heron heron"),
            )
        })
        .collect();
    files.push((
        "now.html".to_string(),
        memory(
            "Now",
            "",
            "what is left of the notes on the river says that one heron still nests by the mill",
        ),
    ));
    let d = boot(vec![Corpus {
        name: "work",
        scope: Some("project"),
        files,
    }])
    .await;
    let body = d.get(&format!("{ASK}&q=heron&limit=3")).await;
    assert_eq!(titles(&body), ["Now"], "{body}");
}
