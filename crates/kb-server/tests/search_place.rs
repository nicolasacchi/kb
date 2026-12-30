//! PLACE: a hit shows the passage where the words of the search stand, names
//! the heading above it with its address in the served page, and says when no
//! word of the search is in the document at all.
//! Every document is plain synthetic text.

mod common;

use kb_core::config::{DefaultsSection, KbConfig, KbSection};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::SocketAddr;

const MODEL: &str = "bge-small-en-v1.5";

struct Daemon {
    _tmp: tempfile::TempDir,
    addr: SocketAddr,
}

/// One corpus, `docs`.
async fn boot(files: &[(&str, String)], model: Option<&str>) -> Daemon {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("docs");
    std::fs::create_dir_all(&dir).unwrap();
    for (rel, text) in files {
        std::fs::write(dir.join(rel), text).unwrap();
    }
    let section = KbSection {
        path: dir,
        skip_patterns: Vec::new(),
        ui: Default::default(),
        embedding_model: model.map(str::to_string),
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
        reconcile_secs: None,
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    };
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut cfg = KbConfig {
        kb: BTreeMap::from([(KbName::new("docs").unwrap(), section)]),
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
    common::wait_docs_listed(addr, "docs", files.len()).await;
    Daemon { _tmp: tmp, addr }
}

impl Daemon {
    /// `words` in lower case ASCII.
    async fn search(&self, words: &str, rest: &str) -> Value {
        let url = format!(
            "http://{}/api/search?q={}&{rest}",
            self.addr,
            words.replace(' ', "%20")
        );
        let resp = reqwest::get(&url).await.unwrap();
        let status = resp.status();
        let body: Value = resp.json().await.unwrap();
        assert_eq!(status, 200, "{url}: {body}");
        assert!(body.get("degraded").is_none(), "{url}: {body}");
        body
    }

    /// The page as the reader's frame gets it.
    async fn served(&self, rel: &str) -> String {
        let id = kb_core::ids::ArtifactId::from_path(rel);
        let resp = reqwest::Client::new()
            .get(format!("http://127.0.0.1:{}/", self.addr.port()))
            .header("Host", format!("{id}.artifacts.localhost:4000"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "{rel}");
        resp.text().await.unwrap()
    }
}

fn hit<'a>(body: &'a Value, title: &str) -> &'a Value {
    let hits = body["hits"].as_array().unwrap();
    hits.iter()
        .find(|h| h["title"] == title)
        .unwrap_or_else(|| panic!("no hit {title:?}: {body}"))
}

fn html(title: &str, rest: &str) -> String {
    let filler = "Plain text goes on here for quite some time. ".repeat(12);
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title></head>\
         <body><h1>{title}</h1><p>{filler}</p>{rest}</body></html>"
    )
}

struct Case {
    rel: &'static str,
    title: &'static str,
    rest: &'static str,
    words: &'static str,
    /// Stands in the passage.
    shows: &'static str,
    /// Its id and its text.
    heading: (&'static str, &'static str),
}

/// In each of these the first word of the search stands in the title, so the
/// line shown was the title again.
const CASES: [Case; 8] = [
    // Common English words.
    Case {
        rel: "van.html",
        title: "The care of a van",
        rest: "<h2 id=\"cost\">What it costs</h2><p>The yearly maintenance comes to nine hundred.</p>",
        words: "cost of the yearly maintenance of a van",
        shows: "yearly maintenance comes",
        heading: ("cost", "What it costs"),
    },
    // Common Italian words, and a heading without an id of its own.
    Case {
        rel: "furgone.html",
        title: "La cura di un furgone",
        rest: "<h2>Quanto costa</h2><p>La manutenzione del furgone è di novecento all'anno.</p>",
        words: "costo della manutenzione di un furgone",
        shows: "manutenzione del furgone",
        heading: ("kb-h-quanto-costa", "Quanto costa"),
    },
    // A list of contents has the words first.
    Case {
        rel: "pond.html",
        title: "The pond handbook",
        rest: "<nav><ul><li><a href=\"#w\">Herons in winter</a></li><li>Reeds</li></ul></nav>\
               <h2>Reeds</h2><p>Cut them in March.</p>\
               <h2 id=\"w\">Herons in winter</h2><p>They stay by the mill.</p>",
        words: "pond herons winter",
        shows: "They stay by the mill.",
        heading: ("w", "Herons in winter"),
    },
    // Only the heading has the words.
    Case {
        rel: "backup.html",
        title: "Backup guide",
        rest: "<h2 id=\"restore\">Restore from backup</h2><p>Stop the daemon first.</p>",
        words: "backup restore",
        shows: "Stop the daemon first.",
        heading: ("restore", "Restore from backup"),
    },
    // Two headings have one id: the section above has its own.
    Case {
        rel: "setup.html",
        title: "Setup of the machines",
        rest: "<h2>Linux</h2><h3>Setup</h3><p>Install the package.</p>\
               <h2>Phone</h2><h3>Setup</h3><p>Hold the camera over the code.</p>",
        words: "setup camera code",
        shows: "Hold the camera",
        heading: ("kb-h-phone", "Phone"),
    },
    // Accents, in the text and not in the search.
    Case {
        rel: "memoria.html",
        title: "Perché la memoria",
        rest: "<h2>Perché si riempie</h2><p>La memoria è già satura dopo un'ora di attività.</p>",
        words: "perche la memoria e gia satura attivita",
        shows: "già satura dopo",
        heading: ("kb-h-perch-si-riempie", "Perché si riempie"),
    },
    // A smaller heading has no address in the page.
    Case {
        rel: "store.html",
        title: "Limits of the store",
        rest: "<h2>Numbers</h2><p>All are fixed.</p><h4>Size</h4><p>One record holds four megabytes.</p>",
        words: "store record megabytes",
        shows: "four megabytes",
        heading: ("kb-h-numbers", "Numbers"),
    },
    // One word stands everywhere, the others in one place.
    Case {
        rel: "cache.html",
        title: "Cache notes",
        rest: "<h2>Why</h2><p>A cache is fast.</p><p>A cache is small.</p>\
               <h2 id=\"ttl\">Lifetimes</h2><p>The proxy cache keeps an entry as its header says.</p>",
        words: "cache proxy header",
        shows: "keeps an entry as its header",
        heading: ("ttl", "Lifetimes"),
    },
];

#[tokio::test]
async fn a_hit_shows_where_the_words_stand_and_names_the_heading() {
    let files: Vec<(&str, String)> = CASES
        .iter()
        .map(|c| (c.rel, html(c.title, c.rest)))
        .collect();
    let d = boot(&files, None).await;
    for c in &CASES {
        for scope in ["kb=docs", "scope=all"] {
            let body = d
                .search(c.words, &format!("mode=keyword&{scope}&limit=20"))
                .await;
            let hit = hit(&body, c.title);
            let shown = hit["snippet"].as_str().unwrap_or_default();
            assert!(shown.contains(c.shows), "{scope} {}: {hit}", c.rel);
            assert!(!shown.contains(c.title), "{scope} {}: {hit}", c.rel);
            assert_eq!(
                (&hit["section"]["id"], &hit["section"]["heading"]),
                (&Value::from(c.heading.0), &Value::from(c.heading.1)),
                "{scope} {}",
                c.rel
            );
            assert!(hit.get("by_meaning").is_none(), "{hit}");
        }
        // The reader scrolls to the first heading with this id: it must be the
        // one that was named.
        let served = d.served(c.rel).await;
        let anchors = kb_core::headings::heading_anchors(&served);
        let (_, sections) = kb_core::parser::text_blocks_sectioned(&served);
        assert!(anchors.iter().any(|(_, id)| id == c.heading.0), "{}", c.rel);
        let first = sections.iter().find(|s| s.id == c.heading.0).unwrap();
        assert_eq!(first.title, c.heading.1, "{}", c.rel);
    }
}

/// Markdown gets the ids of its headings when it is rendered, so none is named.
/// A document that has the words in its title only shows no passage.
#[tokio::test]
async fn markdown_names_no_heading_and_a_title_is_no_passage() {
    let filler = "Plain text goes on here for quite some time. ".repeat(12);
    let d = boot(
        &[
            (
                "mill.md",
                format!(
                    "# Notes of the mill\n\n{filler}\n\n## Flood\n\nThe sluice jams in spring.\n"
                ),
            ),
            ("sluice.html", html("The sluice", "<p>It is of oak.</p>")),
        ],
        None,
    )
    .await;
    for scope in ["kb=docs", "scope=all"] {
        let body = d
            .search("mill sluice spring", &format!("mode=keyword&{scope}"))
            .await;
        let note = hit(&body, "Notes of the mill");
        let shown = note["snippet"].as_str().unwrap_or_default();
        assert!(shown.contains("The sluice jams in spring."), "{note}");
        assert!(note.get("section").is_none(), "{note}");
        let page = hit(&body, "The sluice");
        assert!(page.get("snippet").is_none(), "{page}");
        assert!(page.get("section").is_none(), "{page}");
        assert!(page.get("by_meaning").is_none(), "{page}");
    }
}

/// Gives every text the same vector, so every document is near every search.
#[cfg(unix)]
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

/// The only test of this file with an embedder, so the variable it sets is
/// read by no other.
#[cfg(unix)]
#[tokio::test]
async fn a_hit_without_one_word_of_the_search_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("fake-embedder.sh");
    std::fs::write(&script, FAKE_EMBEDDER).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("KB_EMBEDDER_BIN", &script);

    let d = boot(
        &[
            (
                "garden.html",
                html("Garden", "<p>A zephyrine by the wall.</p>"),
            ),
            ("gru.html", html("Gru", "<p>Il becco della gru.</p>")),
            ("crane.html", html("Crane", "<p>A tall bird.</p>")),
        ],
        Some(MODEL),
    )
    .await;
    for scope in ["kb=docs", "scope=all"] {
        let body = d.search("foglie della zephyrine", scope).await;
        let garden = hit(&body, "Garden");
        assert!(garden.get("by_meaning").is_none(), "{garden}");
        // It has `della`, so the word index returns it too.
        let gru = hit(&body, "Gru");
        assert!(gru.get("bm25_rank").is_some(), "{gru}");
        for near in [gru, hit(&body, "Crane")] {
            assert_eq!(near["by_meaning"], true, "{near}");
            assert!(near.get("snippet").is_none(), "{near}");
            assert!(near.get("section").is_none(), "{near}");
        }
        // Without the vectors nothing was found by meaning.
        let body = d
            .search("foglie della zephyrine", &format!("mode=keyword&{scope}"))
            .await;
        assert!(hit(&body, "Gru").get("by_meaning").is_none(), "{body}");
    }
}
