//! ONERANK: a search over all corpora is one list, over HTTP and with a search
//! by meaning whose distances the test decides.
//!
//! Own test binary on purpose: it sets a process-global variable
//! (`KB_EMBEDDER_BIN`), once and to the same value for every test in it.
#![cfg(unix)]

mod common;

use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use serde_json::Value;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::sync::OnceLock;

const SMALL: &str = "bge-small-en-v1.5";
const BASE: &str = "bge-base-en-v1.5";

/// The distance of a text to every question is in the text: `nearest`,
/// `middling`, `remote` or `farthest`. A text with none of them (a question)
/// is the point they are measured from.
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
      rid=$(printf '%s' "$line" | sed 's/.*"req_id":\([0-9][0-9]*\).*/\1/')
      y=0
      case "$line" in
        *nearest*) y=0.1 ;;
        *middling*) y=0.3 ;;
        *remote*) y=0.6 ;;
        *farthest*) y=2 ;;
      esac
      vec=$(awk -v n="$dim" -v y="$y" 'BEGIN{
        r = sqrt(1 + y * y)
        printf "[%.6f,%.6f", 1 / r, y / r
        for (i = 2; i < n; i++) printf ",0.0"
        printf "]"
      }')
      printf '{"kind":"embed_ok","req_id":%s,"vectors":[%s]}\n' "$rid" "$vec"
      ;;
  esac
done
"#;

fn install_embedder() {
    static SCRIPT: OnceLock<tempfile::TempDir> = OnceLock::new();
    SCRIPT.get_or_init(|| {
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
    model: Option<&'static str>,
    /// (title, body, category)
    docs: &'static [(&'static str, &'static str, &'static str)],
}

struct Daemon {
    _tmp: tempfile::TempDir,
    addr: SocketAddr,
}

async fn boot(server: &str, corpora: &[Corpus]) -> Daemon {
    install_embedder();
    let tmp = tempfile::tempdir().unwrap();
    let daemon_name = format!("one-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut toml = format!(
        "[daemon]\nname = \"{daemon_name}\"\n[server]\n{server}\n\
         [defaults]\ndisable_embedder_fallback = true\n"
    );
    for c in corpora {
        let dir = tmp.path().join(c.name);
        std::fs::create_dir_all(&dir).unwrap();
        for (i, (title, body, category)) in c.docs.iter().enumerate() {
            let html = format!(
                "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
                 <meta name=\"kb-category\" content=\"{category}\"></head>\
                 <body><h1>{title}</h1><p>{body}</p></body></html>"
            );
            std::fs::write(dir.join(format!("{}-{i}.html", c.name)), html).unwrap();
        }
        toml.push_str(&format!("[kb.{}]\npath = {:?}\n", c.name, dir));
        if let Some(model) = c.model {
            toml.push_str(&format!("embedding_model = \"{model}\"\n"));
        }
    }
    let cfg = KbConfig::from_toml_str(&toml).unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    for c in corpora {
        common::wait_docs_listed(addr, c.name, c.docs.len()).await;
    }
    // The models load beside the daemon: wait until every page has its vector.
    let with_model = corpora.iter().filter(|c| c.model.is_some());
    let pages: usize = with_model.map(|c| c.docs.len()).sum();
    common::poll_until("every page to be found by meaning", || async {
        let url = format!("http://{addr}/api/search?q=settle&scope=all&mode=semantic");
        let body: Value = reqwest::get(url).await.ok()?.json().await.ok()?;
        let near = body["hits"].as_array()?.iter();
        let near = near.filter(|h| h["vec_rank"].is_u64()).count();
        (near == pages && body["degraded"].is_null()).then_some(())
    })
    .await;
    Daemon { _tmp: tmp, addr }
}

impl Daemon {
    async fn hits(&self, query: &str) -> Vec<Value> {
        let url = format!("http://{}/api/search?{query}", self.addr);
        let resp = reqwest::get(url).await.unwrap();
        assert!(resp.status().is_success(), "{query}: {}", resp.status());
        let body: Value = resp.json().await.unwrap();
        assert!(body["degraded"].is_null(), "{query}: {body}");
        body["hits"].as_array().unwrap().clone()
    }

    async fn titles(&self, query: &str) -> Vec<String> {
        titles(&self.hits(query).await)
    }
}

fn titles(hits: &[Value]) -> Vec<String> {
    let title = |h: &Value| h["title"].as_str().unwrap().to_string();
    hits.iter().map(title).collect()
}

/// `alpha` comes first by name and has nothing to say; `beta` has the answers.
const FLEET: &[Corpus] = &[
    Corpus {
        name: "alpha",
        model: Some(SMALL),
        docs: &[("Garden diary", "farthest, and one zephyrine", "log")],
    },
    Corpus {
        name: "beta",
        model: Some(SMALL),
        docs: &[
            ("First", "nearest zephyrine zephyrine zephyrine", "guide"),
            ("Second", "middling zephyrine zephyrine", "guide"),
            ("Superb third", "remote and nothing else", "guide"),
        ],
    },
];

const ANSWERS: [&str; 4] = ["First", "Second", "Superb third", "Garden diary"];

#[tokio::test]
async fn the_best_of_a_poor_corpus_does_not_stand_between_the_answers() {
    let d = boot("", FLEET).await;
    let all = d.hits("q=zephyrine&scope=all&limit=10").await;
    // The diary is found by both searches, the third by meaning alone.
    assert_eq!(titles(&all)[..2], ANSWERS[..2], "{all:?}");
    let semantic = d.hits("q=zephyrine&scope=all&mode=semantic").await;
    assert_eq!(titles(&semantic), ANSWERS, "{semantic:?}");

    // A hit names its places in the lists of all corpora.
    let places = |h: &Value| (h["vec_rank"].as_u64(), h["bm25_rank"].as_u64());
    assert_eq!(places(&all[0]), (Some(0), Some(0)), "{all:?}");
    assert_eq!(places(&all[1]), (Some(1), Some(1)), "{all:?}");
    let diary = all.iter().find(|h| h["kb"] == "alpha").unwrap();
    assert_eq!(places(diary), (Some(3), Some(2)), "{all:?}");

    // What a filter takes out has no place in them.
    let logs = d.hits("q=zephyrine&scope=all&category=log").await;
    assert_eq!(titles(&logs), ["Garden diary"], "{logs:?}");
    assert_eq!(places(&logs[0]), (Some(0), Some(0)), "{logs:?}");

    // A longer answer begins with the shorter one.
    let short = d.titles("q=zephyrine&scope=all&limit=2").await;
    assert_eq!(short, titles(&all)[..2]);

    // The corpora left are one list too.
    let few = d.hits("q=zephyrine&scope=all&except=beta").await;
    assert_eq!(titles(&few), ["Garden diary"], "{few:?}");
}

#[tokio::test]
async fn the_setting_brings_the_old_order_back() {
    let d = boot("search_ranking = \"per-corpus\"", FLEET).await;
    let all = d.hits("q=zephyrine&scope=all").await;
    let at = all.iter().position(|h| h["kb"] == "alpha").unwrap();
    assert!(at < 2, "the best hit of each corpus comes first: {all:?}");
    assert_eq!(all[at]["vec_rank"], 0, "a place in its own corpus: {all:?}");
    // `per` stands in "Superb" and lifts it.
    let one = d.titles("q=per%20otter&kb=beta").await;
    assert_eq!(one[0], "Superb third", "{one:?}");
}

#[tokio::test]
async fn a_small_word_lifts_no_title_in_one_corpus_or_in_all() {
    let d = boot("", FLEET).await;
    for scope in ["kb=beta", "scope=all"] {
        let found = d.titles(&format!("q=per%20otter&{scope}")).await;
        assert_eq!(found[..3], ANSWERS[..3], "{scope}");
        // A word that means something still does.
        let found = d.titles(&format!("q=superb%20otter&{scope}")).await;
        assert_eq!(found[0], "Superb third", "{scope}");
    }
}

#[tokio::test]
async fn a_note_on_another_model_does_not_lead_and_words_alone_are_not_buried() {
    let docs = Corpus {
        name: "docs",
        model: Some(SMALL),
        docs: &[
            ("First", "nearest otter otter otter", "guide"),
            ("Second", "middling otter otter", "guide"),
            ("Third", "remote otter", "guide"),
        ],
    };
    let notes = Corpus {
        name: "anotes",
        model: Some(BASE),
        docs: &[("Weekly note", "nearest in its own model", "note")],
    };
    let plain = Corpus {
        name: "words",
        model: None,
        docs: &[("Heron log", "the heron stands on one leg", "log")],
    };
    let d = boot("", &[notes, docs, plain]).await;
    let found = d.titles("q=otter&scope=all").await;
    assert_eq!(found, ["First", "Second", "Third", "Weekly note"]);
    // Only a corpus without vectors has the word: its hit is not put behind all
    // that is somehow near in meaning.
    let q = "q=which%20heron%20stands%20here&scope=all";
    let found = d.titles(q).await;
    assert_eq!(found[0], "Heron log", "{found:?}");
    assert_eq!(found.len(), 5, "{found:?}");
}

/// `N` pages; the first has `body`, the others nothing to do with it.
const fn pages<const N: usize>(
    title: &'static str,
    body: &'static str,
) -> [(&'static str, &'static str, &'static str); N] {
    let mut pages = [("Page", "some plain words about other things", "log"); N];
    pages[0] = (title, body, "log");
    pages
}

#[tokio::test]
async fn a_small_corpus_is_not_hidden_behind_a_large_one() {
    // BM25 calls a word rarer the larger the corpus is, so the page that says it
    // three times would stand behind the one that says it once.
    const LARGE: &[(&str, &str, &str)] = &pages::<40>("Large", "one zephyrine among plain words");
    const SMALL_ONE: &[(&str, &str, &str)] = &pages::<8>("Small", "zephyrine zephyrine zephyrine");
    let corpus = |name, docs| Corpus {
        name,
        model: None,
        docs,
    };
    let fleet = [corpus("alarge", LARGE), corpus("small", SMALL_ONE)];
    let d = boot("", &fleet).await;
    for mode in ["keyword", "hybrid"] {
        let q = format!("q=zephyrine&scope=all&mode={mode}");
        assert_eq!(d.titles(&q).await, ["Small", "Large"], "{mode}");
    }
}
