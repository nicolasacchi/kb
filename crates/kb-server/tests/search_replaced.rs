//! KEPTREPL: a search that asks for memories by kind (`holds=memory`) shows
//! what holds now. A forgotten memory is gone, and a replaced one stands last
//! and names the memory in its place, also when that one is in another corpus.
//! A search that does not ask for the kind is unchanged.
//!
//! SAMEFILTERS: `project=`, `since_unix=` and `until_unix=` keep what is of a
//! project and of a period, and the answer says what was applied.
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
    /// Its folder, where that is not called like it.
    folder: &'static str,
    scope: Option<&'static str>,
    files: Vec<(String, String)>,
}

fn corpus(name: &'static str, scope: Option<&'static str>, files: Vec<(&str, String)>) -> Corpus {
    Corpus {
        name,
        folder: name,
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
        let dir = tmp.path().join(c.folder);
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
        // One page of the list has 200 at most.
        common::wait_docs_listed(addr, c.name, c.files.len().min(200)).await;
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
        folder: "work",
        scope: Some("project"),
        files,
    }])
    .await;
    let body = d.get(&format!("{ASK}&q=heron&limit=3")).await;
    assert_eq!(titles(&body), ["Now"], "{body}");
}

fn page(title: &str) -> String {
    format!(
        "<html><head><title>{title}</title></head><body><h1>{title}</h1>\
         <p>a heron stood in the pond</p></body></html>"
    )
}

/// The project `orchard`: a corpus with its name, one that lies in its folder,
/// the memories of its own and one of all projects that is linked to it, which
/// has replaced another.
async fn orchard() -> Daemon {
    let heron = "a heron was seen near the bridge";
    let d = boot(vec![
        corpus(
            "orchard",
            None,
            vec![("barn.html", page("Barn")), ("gate.html", page("Gate"))],
        ),
        Corpus {
            folder: "away/orchard",
            ..corpus("handbook", None, vec![("rules.html", page("Rules"))])
        },
        corpus("other", None, vec![("pond.html", page("Pond"))]),
        corpus(
            "memory-orchard",
            Some("project"),
            vec![("own.html", memory("Own", "", heron))],
        ),
        corpus(
            "memory-other",
            Some("project"),
            vec![("else.html", memory("Else", "", heron))],
        ),
        corpus(
            "shared",
            Some("global"),
            vec![
                ("old.html", memory("Old", "", heron)),
                ("free.html", memory("Free", "", heron)),
                (
                    "linked.html",
                    memory("Linked", &supersedes("old.html"), heron),
                ),
            ],
        ),
    ])
    .await;
    let links = format!(
        "http://{}/api/kb/shared/memories/{}/links",
        d.addr,
        id_of("linked.html")
    );
    let put = reqwest::Client::new()
        .put(links)
        .json(&json!({"global": false, "linked_kbs": ["orchard"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(put.status(), 200);
    d
}

const DOCUMENTS: &str = "/api/search?scope=all&mode=keyword&holds=documents,files";

fn sorted(body: &Value) -> Vec<&str> {
    let mut got = titles(body);
    got.sort_unstable();
    got
}

/// With words and without: the same documents, and the answer names the corpora.
#[tokio::test]
async fn documents_of_a_project_are_those_of_the_corpora_kb_knows_to_be_its() {
    let d = orchard().await;
    for q in ["heron", ""] {
        let body = d.get(&format!("{DOCUMENTS}&q={q}&project=orchard")).await;
        assert_eq!(sorted(&body), ["Barn", "Gate", "Rules"], "{q:?}: {body}");
        assert_eq!(
            body["narrowed"]["corpora"],
            json!(["handbook", "orchard"]),
            "{body}"
        );
        assert_eq!(body["narrowed"]["cut"], false);

        // Nothing is shown unfiltered for a name that nobody has.
        let body = d.get(&format!("{DOCUMENTS}&q={q}&project=nowhere")).await;
        assert!(titles(&body).is_empty(), "{q:?}: {body}");
        assert_eq!(body["narrowed"]["corpora"], json!([]));
        assert_eq!(body["narrowed"]["projects"], json!([]));

        let one = format!("/api/search?mode=keyword&q={q}&project=orchard&kb=");
        assert_eq!(sorted(&d.get(&format!("{one}orchard")).await).len(), 2);
        let body = d.get(&format!("{one}other")).await;
        assert!(titles(&body).is_empty(), "{q:?}: {body}");
    }
    // A request without a choice says nothing of one.
    let body = d.get(&format!("{DOCUMENTS}&q=heron&project=%20")).await;
    assert_eq!(titles(&body).len(), 4);
    assert!(body.get("narrowed").is_none(), "{body}");
}

/// Its own corpus and the links, as recall decides. One that was replaced is
/// there when the one in its place is, and one for every project is not.
#[tokio::test]
async fn memories_of_a_project_are_its_own_and_the_linked_ones() {
    let d = orchard().await;
    for q in ["heron", ""] {
        let body = d.get(&format!("{ASK}&q={q}&project=orchard")).await;
        assert_eq!(sorted(&body), ["Linked", "Old", "Own"], "{q:?}: {body}");
        assert_eq!(titles(&body).last(), Some(&"Old"), "{q:?}: {body}");
        assert_eq!(
            body["narrowed"]["corpora"],
            json!(["memory-orchard", "shared"])
        );
        let body = d.get(&format!("{ASK}&q={q}&project=other")).await;
        assert_eq!(titles(&body), ["Else"], "{q:?}: {body}");
    }
}

/// The start is in the period, the end is not.
#[tokio::test]
async fn a_period_keeps_what_changed_in_it() {
    let d = orchard().await;
    let body = d.get(&format!("{DOCUMENTS}&q=heron&detail=full")).await;
    let changed = |title: &str| hit(&body, title)["mtime_unix"].as_i64().unwrap();
    let (barn, gate) = (changed("Barn"), changed("Gate"));
    assert!(barn < gate, "{body}");
    for q in ["heron", ""] {
        let ask = format!("/api/search?mode=keyword&kb=orchard&q={q}");
        for (period, want) in [
            (format!("since_unix={barn}"), vec!["Barn", "Gate"]),
            (format!("since_unix={gate}"), vec!["Gate"]),
            (format!("until_unix={gate}"), vec!["Barn"]),
            (format!("since_unix={barn}&until_unix={gate}"), vec!["Barn"]),
            // The later of two starts counts.
            (format!("since=day&since_unix={gate}"), vec!["Gate"]),
        ] {
            let body = d.get(&format!("{ask}&{period}")).await;
            assert_eq!(sorted(&body), want, "{q:?} {period}: {body}");
            assert!(body["narrowed"].get("projects").is_none(), "{body}");
        }
        let body = d
            .get(&format!(
                "{DOCUMENTS}&q={q}&project=orchard&since_unix={gate}"
            ))
            .await;
        assert_eq!(sorted(&body), ["Gate", "Rules"], "{body}");
        assert_eq!(body["narrowed"]["since_unix"], gate);
    }
    let refused = reqwest::get(format!(
        "http://{}{DOCUMENTS}&q=heron&since_unix=9&until_unix=9",
        d.addr
    ));
    assert_eq!(refused.await.unwrap().status(), 400);
}

/// More rows have the word than are looked through: that is said.
#[tokio::test]
async fn a_choice_made_among_the_first_rows_only_says_so() {
    let files = |n: usize| -> Vec<(String, String)> {
        (0..n)
            .map(|i| (format!("p-{i}.html"), page(&format!("P {i}"))))
            .collect()
    };
    let d = boot(vec![
        Corpus {
            files: files(401),
            ..corpus("many", None, Vec::new())
        },
        Corpus {
            files: files(3),
            ..corpus("few", None, Vec::new())
        },
    ])
    .await;
    let cut = |body: &Value| body["narrowed"]["cut"].as_bool().unwrap();
    let ask = format!("{DOCUMENTS}&q=heron&since_unix=1");
    common::poll_until("every page to be searchable", || async {
        cut(&d.get(&ask).await).then_some(())
    })
    .await;
    assert!(!cut(&d.get(&format!("{ask}&except=many")).await));
    // A whole corpus is of its project: nothing in it is left out.
    let ask = format!("{DOCUMENTS}&q=heron&project=many");
    assert!(!cut(&d.get(&ask).await));
}
