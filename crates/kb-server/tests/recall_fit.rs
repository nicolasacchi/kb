//! Memory recall returns memories only, those of the asking project and the
//! global ones, and with `[memory] min_similarity` none that is off topic.
//!
//! Own test binary on purpose: it sets process-global env (`KB_EMBEDDER_BIN`),
//! once and to the same value for every test in it.
#![cfg(unix)]

mod common;

use kb_core::config::{DefaultsSection, KbConfig, KbSection, MemorySection, UiSection};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::sync::OnceLock;

/// Three directions, at right angles: a text about the heron (or its other
/// name, the wader), an `offtopic` text, and everything else. It fails on a
/// text with `deadquery` in it.
const FAKE_EMBEDDER: &str = r#"#!/bin/sh
unit() {
  awk -v at="$1" 'BEGIN{
    for (i = 0; i < 384; i++) printf "%s%s", (i ? "," : "["), (i == at ? "1.0" : "0.0")
    printf "]"
  }'
}
heron=$(unit 0)
other=$(unit 1)
offtopic=$(unit 2)
printf '{"kind":"ready","model":"bge-small-en-v1.5","dim":384}\n'
while IFS= read -r line; do
  case "$line" in
    *'"kind":"shutdown"'*) exit 0 ;;
    *'"kind":"embed"'*) ;;
    *) continue ;;
  esac
  rid=$(printf '%s' "$line" | sed 's/.*"req_id":\([0-9][0-9]*\).*/\1/')
  case "$line" in
    *deadquery*)
      printf '{"kind":"error","req_id":%s,"msg":"fake embedder down"}\n' "$rid"
      continue ;;
    *heron*|*wader*) vec=$heron ;;
    *offtopic*) vec=$offtopic ;;
    *) vec=$other ;;
  esac
  printf '{"kind":"embed_ok","req_id":%s,"vectors":[%s]}\n' "$rid" "$vec"
done
"#;

fn install_fake_embedder() {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-embedder.sh");
        std::fs::write(&script, FAKE_EMBEDDER).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("KB_EMBEDDER_BIN", &script);
        dir
    });
}

struct Corpus {
    name: &'static str,
    scope: &'static str,
    category: Option<&'static str>,
    embeds: bool,
    files: Vec<(&'static str, String)>,
}

fn corpus(name: &'static str, scope: &'static str, files: Vec<(&'static str, String)>) -> Corpus {
    Corpus {
        name,
        scope,
        category: None,
        embeds: false,
        files,
    }
}

/// A memory created in the future, so its age (and with it its score) is the
/// same in two requests. `metas` goes into its head.
fn memory(title: &str, salience: &str, metas: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <meta name=\"kb-category\" content=\"memory-user\">\
         <meta name=\"kb-created\" content=\"4102444800\">\
         <meta name=\"kb-salience\" content=\"{salience}\">{metas}</head>\
         <body><h1>{title}</h1><p>{body}</p></body></html>"
    )
}

/// What a finished job left in the sessions corpus: a document, no transcript.
fn job_report() -> (&'static str, String) {
    let html = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Job report</title>\
                <meta name=\"kb-category\" content=\"report\"></head>\
                <body><h1>Job report</h1><p>the quokka job counted every quokka</p></body></html>";
    ("report.html", html.to_string())
}

struct Daemon {
    _tmp: tempfile::TempDir,
    addr: SocketAddr,
}

async fn boot(corpora: Vec<Corpus>, min_similarity: Option<f32>) -> Daemon {
    install_fake_embedder();
    let tmp = tempfile::tempdir().unwrap();
    let daemon_name = format!("fit-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    for c in &corpora {
        let dir = tmp.path().join(c.name);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, html) in &c.files {
            std::fs::write(dir.join(name), html).unwrap();
        }
        kb_map.insert(
            KbName::new(c.name).unwrap(),
            KbSection {
                path: dir,
                skip_patterns: Vec::new(),
                ui: UiSection::default(),
                embedding_model: c.embeds.then(|| "bge-small-en-v1.5".to_string()),
                reranker_model: None,
                chunked_embeddings: false,
                graph_boost: None,
                outbound: None,
                atlas: None,
                templates: BTreeMap::new(),
                memory_scope: Some(c.scope.to_string()),
                project_slugs: Vec::new(),
                default_search_category: c.category.map(str::to_string),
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
    let mut cfg = KbConfig {
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        memory: MemorySection {
            min_similarity,
            ..Default::default()
        },
        kb: kb_map,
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

    async fn recall(&self, query: &str) -> Value {
        self.get(&format!("/api/memory/recall?limit=20&{query}"))
            .await
    }

    /// Wait until both memories of [`heron_and_receipts`] have a vector: the
    /// query shares no word with them.
    async fn wait_vectors(&self) {
        common::poll_until("both vectors", || async {
            let got = self.recall("q=wader&no_floor=true").await;
            (got["hits"].as_array().unwrap().len() == 2).then_some(())
        })
        .await;
    }

    /// Wait until `n` of the memories about `word` have their links.
    async fn wait_links(&self, word: &str, n: usize) {
        let path = format!("/api/memory/recall?q={word}&limit=50");
        common::poll_until("the memory links", || async {
            let got = self.get(&path).await;
            let hits = got["hits"].as_array().unwrap();
            let linked = |h: &&Value| !h["linked_kbs"].as_array().unwrap().is_empty();
            (hits.iter().filter(linked).count() == n).then_some(())
        })
        .await;
    }
}

/// The sorted titles of `body[rows]`.
fn titles(body: &Value, rows: &str) -> Vec<String> {
    let mut titles: Vec<String> = body[rows]
        .as_array()
        .unwrap_or_else(|| panic!("no {rows}: {body}"))
        .iter()
        .map(|h| h["title"].as_str().unwrap().to_string())
        .collect();
    titles.sort();
    titles
}

fn heron_and_receipts() -> Vec<Corpus> {
    let mut mem = corpus(
        "mem",
        "global",
        vec![
            (
                "heron.html",
                memory("Heron Log", "0.9", "", "the heron stands in the shallows"),
            ),
            (
                "tax.html",
                memory("Tax Notes", "0.8", "", "receipts are due in spring"),
            ),
        ],
    );
    mem.embeds = true;
    // Without an embedder: it answers from keywords, so no floor concerns it.
    let kw = corpus(
        "kw",
        "global",
        vec![(
            "drawer.html",
            memory("Drawer", "0.7", "", "old receipts sit in a drawer"),
        )],
    );
    vec![mem, kw]
}

#[tokio::test]
async fn without_min_similarity_a_recall_is_what_it_was() {
    let d = boot(heron_and_receipts(), None).await;
    d.wait_vectors().await;
    let got = d.recall("q=wader").await;
    // The off-topic memory fills the page, as it always did.
    assert_eq!(titles(&got, "hits"), ["Heron Log", "Tax Notes"], "{got}");
    let hits = got["hits"].as_array().unwrap();
    assert_eq!(hits[0]["title"], "Heron Log");
    // The new fields change no score: it is the product of the factors.
    for h in hits {
        let of = |k: &str| h[k].as_f64().unwrap();
        let want = of("rel") * of("salience") * of("decay") * of("relevance_factor");
        assert!((of("score") - want).abs() < 1e-6, "{h}");
        assert_eq!(h["text_match"], false, "{h}");
    }
    assert_eq!(hits[0]["relevance_factor"], 1.0, "{got}");
    assert_eq!(hits[1]["relevance_factor"], 0.0, "{got}");
    // `no_floor` lifts every floor, and there was none to lift.
    let open = d.recall("q=wader&no_floor=true").await;
    assert_eq!(got["hits"], open["hits"]);
}

#[tokio::test]
async fn min_similarity_drops_what_is_neither_near_nor_a_text_match() {
    let d = boot(heron_and_receipts(), Some(0.5)).await;
    d.wait_vectors().await;

    // Near, and shares no word.
    let got = d.recall("q=wader").await;
    assert_eq!(titles(&got, "hits"), ["Heron Log"], "{got}");
    let hit = &got["hits"][0];
    assert_eq!(hit["text_match"], false, "{hit}");
    assert!(
        hit["vector_distance"].as_f64().unwrap().abs() < 1e-4,
        "{hit}"
    );

    // Nothing fits: no hit, no failure, and nothing put in its place.
    let none = d.recall("q=offtopic").await;
    assert_eq!(none["hits"], serde_json::json!([]), "{none}");
    assert!(none.get("degraded").is_none(), "{none}");
    let turn = d.get("/api/turn?q=offtopic&lanes=recall").await;
    assert_eq!(turn["recalled"], serde_json::json!([]), "{turn}");

    // A pin protects against decay, not against being off topic.
    let all = d.recall("q=").await;
    assert_eq!(
        titles(&all, "hits"),
        ["Drawer", "Heron Log", "Tax Notes"],
        "no query, no floor: {all}"
    );
    let rows = all["hits"].as_array().unwrap();
    let tax = rows.iter().find(|h| h["title"] == "Tax Notes").unwrap();
    assert!(tax.get("vector_distance").is_none() && tax.get("text_match").is_none());
    let pin = format!(
        "http://{}/api/kb/mem/memories/{}/pin",
        d.addr,
        tax["id"].as_str().unwrap()
    );
    let pinned = reqwest::Client::new().post(pin).send().await.unwrap();
    assert!(pinned.status().is_success());
    let none = d.recall("q=offtopic").await;
    assert_eq!(none["hits"], serde_json::json!([]), "{none}");

    // A keyword match stays, however far its vector is.
    let word = d.recall("q=offtopic%20spring").await;
    assert_eq!(titles(&word, "hits"), ["Tax Notes"], "{word}");
    let hit = &word["hits"][0];
    assert_eq!(hit["text_match"], true, "{hit}");
    let distance = hit["vector_distance"].as_f64().unwrap();
    assert!((distance - 2.0).abs() < 1e-4, "a right angle: {hit}");

    let open = d.recall("q=offtopic&no_floor=true").await;
    assert_eq!(titles(&open, "hits"), ["Heron Log", "Tax Notes"], "{open}");
}

/// The configuration is not refused at a first boot. A percentage in place of a
/// similarity must not hide what shares no word with the query.
#[tokio::test]
async fn a_min_similarity_out_of_range_is_no_floor() {
    let d = boot(heron_and_receipts(), Some(35.0)).await;
    d.wait_vectors().await;
    let got = d.recall("q=wader").await;
    assert_eq!(titles(&got, "hits"), ["Heron Log", "Tax Notes"], "{got}");
}

#[tokio::test]
async fn a_corpus_that_fell_back_to_keywords_meets_no_floor() {
    let d = boot(heron_and_receipts(), Some(0.5)).await;
    let got = d.recall("q=receipts%20deadquery").await;
    assert_eq!(titles(&got, "hits"), ["Drawer", "Tax Notes"], "{got}");
    for h in got["hits"].as_array().unwrap() {
        assert_eq!(h["text_match"], true, "{h}");
        assert!(h.get("vector_distance").is_none(), "{h}");
    }
    let degraded = got["degraded"].as_array().unwrap();
    assert_eq!(degraded.len(), 1, "{got}");
    assert_eq!(degraded[0]["kb"], "mem");
    assert_eq!(degraded[0]["lane"], "recall.vector");
    assert_eq!(degraded[0]["error_class"], "embed");
}

#[tokio::test]
async fn a_sessions_corpus_takes_no_part_in_recall() {
    for (name, category) in [
        ("sessions", None),
        // A corpus that says so is the one, whatever it is called.
        ("history", Some("memory-session")),
    ] {
        let fact = memory("Quokka fact", "0.8", "", "a quokka eats leaves");
        let mut sessions = corpus(name, "global", vec![job_report()]);
        sessions.category = category;
        let d = boot(
            vec![corpus("mem", "global", vec![("fact.html", fact)]), sessions],
            None,
        )
        .await;
        for query in [
            "q=quokka",
            "q=quokka&scope=global",
            "q=quokka&no_floor=true",
            "q=",
        ] {
            let got = d.recall(query).await;
            assert_eq!(titles(&got, "hits"), ["Quokka fact"], "{name} {query}");
        }
        let turn = d.get("/api/turn?q=quokka").await;
        assert_eq!(titles(&turn, "recalled"), ["Quokka fact"], "{name}");
        assert!(!turn["text"].as_str().unwrap().contains("Job report"));
        let pack = d.get("/api/context?q=quokka").await;
        assert_eq!(titles(&pack, "memories"), ["Quokka fact"], "{name}");
        // Its scope is what keeps it out of the pack's artifact search, and
        // out of the reader and guest grants. It stays as configured.
        assert_eq!(pack["artifacts_matched"], 0, "{name}: {pack}");
        let kbs = d.get("/api/kbs?counts=false").await;
        let row = kbs.as_array().unwrap().iter().find(|k| k["name"] == name);
        assert_eq!(row.unwrap()["memory_scope"], "global");
    }
}

fn quokka(title: &str, linked: &str) -> String {
    let links = match linked {
        "" => String::new(),
        kbs => format!("<meta name=\"kb-linked-kbs\" content=\"{kbs}\">"),
    };
    let metas = format!("<meta name=\"kb-tags\" content=\"quokka\">{links}");
    memory(title, "0.8", &metas, "a quokka eats leaves")
}

/// The same scope through the three routes: what `kb recall`, `kb turn` and
/// `kb context` send for the project `slug`.
async fn scoped(d: &Daemon, slug: &str) -> [Vec<String>; 3] {
    let scope = format!("project=memory-{slug}&visible_to={slug},memory-{slug}");
    let recall = d.recall(&format!("q=quokka&{scope}")).await;
    let turn = d
        .get(&format!("/api/turn?q=quokka&lanes=recall&{scope}"))
        .await;
    let pack = d
        .get(&format!(
            "/api/context?q=quokka&memory_project=memory-{slug}&memory_visible_to={slug},memory-{slug}"
        ))
        .await;
    [
        titles(&recall, "hits"),
        titles(&turn, "recalled"),
        titles(&pack, "memories"),
    ]
}

#[tokio::test]
async fn a_project_without_a_corpus_reads_the_global_memories_only() {
    let d = boot(
        vec![
            corpus(
                "mem",
                "global",
                vec![
                    ("shared.html", quokka("Shared", "")),
                    ("mine.html", quokka("Mine", "new")),
                    ("other.html", quokka("Other", "elsewhere")),
                ],
            ),
            corpus(
                "memory-a",
                "project",
                vec![("a.html", quokka("Of project a", ""))],
            ),
        ],
        None,
    )
    .await;
    d.wait_links("quokka", 2).await;
    for got in scoped(&d, "new").await {
        assert_eq!(got, ["Mine", "Shared"]);
    }
    for got in scoped(&d, "a").await {
        assert_eq!(got, ["Of project a", "Shared"]);
    }
    let everything = ["Mine", "Of project a", "Other", "Shared"];
    let all = d.recall("q=quokka&scope=all").await;
    assert_eq!(titles(&all, "hits"), everything, "{all}");
    let turn = d.get("/api/turn?q=quokka&lanes=recall").await;
    assert_eq!(titles(&turn, "recalled"), everything, "{turn}");
}

/// The sessions corpus is `global` too, but recall does not read it: a scope
/// that leaves only that one would answer nothing.
#[tokio::test]
async fn without_a_global_corpus_an_unknown_project_reads_everything() {
    let d = boot(
        vec![
            corpus("memory-a", "project", vec![("a.html", quokka("A", ""))]),
            corpus("memory-b", "project", vec![("b.html", quokka("B", "b"))]),
            corpus("sessions", "global", vec![job_report()]),
        ],
        None,
    )
    .await;
    let turn = d
        .get("/api/turn?q=quokka&lanes=recall&project=memory-new&visible_to=new,memory-new")
        .await;
    assert_eq!(titles(&turn, "recalled"), ["A", "B"], "{turn}");
}

/// 25 memories that match better than the one of this project, more than a
/// recall of 5 fetches: they are linked elsewhere.
#[tokio::test]
async fn unusable_memories_do_not_crowd_out_the_usable_one() {
    let mut files = vec![(
        "good.html",
        memory(
            "Field log",
            "0.8",
            "<meta name=\"kb-tags\" content=\"numbat\">",
            "after a long wet winter the rangers finally wrote down where a numbat was seen",
        ),
    )];
    let names: Vec<&'static str> = (0..25)
        .map(|i| &*Box::leak(format!("n{i:02}.html").into_boxed_str()))
        .collect();
    let elsewhere = "<meta name=\"kb-linked-kbs\" content=\"elsewhere\">";
    for name in names {
        files.push((
            name,
            memory("Numbat", "0.8", elsewhere, "numbat numbat numbat"),
        ));
    }
    let d = boot(vec![corpus("mem", "global", files)], None).await;
    d.wait_links("numbat", 25).await;
    let got = d
        .get("/api/memory/recall?q=numbat&limit=5&visible_to=new,memory-new")
        .await;
    assert_eq!(titles(&got, "hits"), ["Field log"], "{got}");
    let got = d
        .get("/api/memory/recall?q=&limit=5&visible_to=new,memory-new")
        .await;
    assert_eq!(titles(&got, "hits"), ["Field log"], "{got}");
}

/// A global corpus with one memory of each kind, all of them a text match for
/// `button`, and the corpus of project `atlas`.
fn shared_memories() -> Vec<Corpus> {
    // As many buttons as the title has letters: the order in the corpus is
    // the same in two requests.
    let of = |title: &str, metas: &str| {
        let body = "button ".repeat(title.len());
        memory(title, "0.8", metas, &body)
    };
    let tags = |csv: &str| format!("<meta name=\"kb-tags\" content=\"{csv}\">");
    let everywhere = "<meta name=\"kb-global\" content=\"true\">";
    let linked = "<meta name=\"kb-linked-kbs\" content=\"atlas\">";
    vec![
        corpus(
            "mem",
            "global",
            vec![
                ("bakery.html", of("Bakery shop", &tags("bakery"))),
                (
                    "bakery-all.html",
                    of("Bakery for all", &(tags("bakery") + everywhere)),
                ),
                // No tags of its own: the indexer stores the folder names.
                ("plain.html", of("Plain", "")),
                ("person.html", of("Person", &tags("preference,bakery"))),
                ("maps.html", of("Maps", &tags("maps,atlas"))),
                ("linked.html", of("Linked one", &(tags("bakery") + linked))),
            ],
        ),
        corpus(
            "memory-atlas",
            "project",
            vec![("own.html", of("Own", &tags("roads")))],
        ),
    ]
}

const ATLAS: &str = "project=memory-atlas&visible_to=atlas,memory-atlas";

/// A memory saved for every project is shown to one only when it is for every
/// project, about this one, or about what is asked. The answer says how many
/// it left out, and what stays has the score it had.
#[tokio::test]
async fn a_shared_memory_about_something_else_is_left_out_and_counted() {
    let d = boot(shared_memories(), None).await;
    d.wait_links("button", 1).await;

    let got = d.recall(&format!("q=button&{ATLAS}")).await;
    assert_eq!(
        titles(&got, "hits"),
        ["Linked one", "Maps", "Own", "Person"],
        "{got}"
    );
    assert_eq!(got["left_out"], 3, "{got}");
    assert!(got.get("degraded").is_none(), "{got}");

    // Asked for by name.
    let asked = d.recall(&format!("q=button%20bakery&{ATLAS}")).await;
    let shown = titles(&asked, "hits");
    assert!(shown.contains(&"Bakery shop".to_string()), "{asked}");
    assert!(shown.contains(&"Bakery for all".to_string()), "{asked}");
    assert_eq!(asked["left_out"], 1, "{asked}");

    // `mem` is the folder of "Plain", not a tag somebody gave it.
    let folder = d.recall(&format!("q=button%20mem&{ATLAS}")).await;
    assert_eq!(folder["left_out"], 3, "{folder}");

    // The two other ways a session asks say the same.
    let turn = d
        .get(&format!("/api/turn?q=button&lanes=recall&{ATLAS}"))
        .await;
    assert_eq!(
        titles(&turn, "recalled"),
        ["Linked one", "Maps", "Own", "Person"],
        "{turn}"
    );
    assert_eq!(turn["left_out"], 3, "{turn}");
    let pack = d
        .get("/api/context?q=button&memory_project=memory-atlas&memory_visible_to=atlas,memory-atlas")
        .await;
    assert_eq!(
        titles(&pack, "memories"),
        ["Linked one", "Maps", "Own", "Person"],
        "{pack}"
    );

    // Nothing is filtered where the answer is meant to be whole.
    for whole in [
        "q=button".to_string(),
        format!("q=button&no_floor=true&{ATLAS}"),
        format!("q=&{ATLAS}"),
    ] {
        let all = d.recall(&whole).await;
        assert_eq!(all["hits"].as_array().unwrap().len(), 7, "{whole}: {all}");
        assert!(all.get("left_out").is_none(), "{whole}: {all}");
    }

    // A filter and no score: what stays keeps its place and its factors.
    let all = d.recall("q=button").await;
    let factors = |body: &Value, title: &str| {
        let hits = body["hits"].as_array().unwrap();
        let hit = hits.iter().find(|h| h["title"] == title).unwrap();
        [
            hit["rel"].clone(),
            hit["salience"].clone(),
            hit["decay"].clone(),
        ]
    };
    for title in ["Linked one", "Maps", "Own", "Person"] {
        assert_eq!(factors(&got, title), factors(&all, title), "{title}");
    }
}

/// A pin says a memory is for all. Without one, nothing fitting is an empty
/// answer, not a failure.
#[tokio::test]
async fn a_pinned_shared_memory_stays_and_an_empty_answer_is_allowed() {
    let bakery = memory(
        "Bakery",
        "0.8",
        "<meta name=\"kb-tags\" content=\"bakery\">",
        "the button on the page is round",
    );
    let d = boot(
        vec![corpus("mem", "global", vec![("bakery.html", bakery)])],
        None,
    )
    .await;
    let path = "q=button&visible_to=atlas,memory-atlas";
    let none = d.recall(path).await;
    assert_eq!(none["hits"], serde_json::json!([]), "{none}");
    assert_eq!(none["left_out"], 1, "{none}");
    assert!(none.get("degraded").is_none(), "{none}");

    let id = d.recall("q=button").await["hits"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let pin = format!("http://{}/api/kb/mem/memories/{id}/pin", d.addr);
    let pinned = reqwest::Client::new().post(pin).send().await.unwrap();
    assert!(pinned.status().is_success());
    let got = d.recall(path).await;
    assert_eq!(titles(&got, "hits"), ["Bakery"], "{got}");
    assert!(got.get("left_out").is_none(), "{got}");
}

/// Links that cannot be read are no proof that a memory is about something
/// else: nothing is left out then.
#[tokio::test]
async fn unreadable_links_leave_no_shared_memory_out() {
    let d = boot(shared_memories(), None).await;
    d.wait_links("button", 1).await;
    let daemon_name = format!(
        "fit-{}",
        d._tmp.path().file_name().unwrap().to_string_lossy()
    );
    let paths = KbPaths::rooted_at(d._tmp.path(), daemon_name);
    let db = rusqlite::Connection::open(paths.kb_sqlite(&KbName::new("mem").unwrap())).unwrap();
    db.execute_batch("DROP TABLE memory_links").unwrap();
    let got = d.recall(&format!("q=button&{ATLAS}")).await;
    assert!(
        titles(&got, "hits").contains(&"Linked one".to_string()),
        "{got}"
    );
    assert!(got.get("left_out").is_none(), "{got}");
}
