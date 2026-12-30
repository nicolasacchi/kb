//! `GET /api/desk` and `GET /api/kbs` answer from rows the storage handle keeps
//! until a document changes (`StorageHandle::{docs_in_folder, count_rows,
//! newest_doc_at}`).
//! After everything that can change a document, the kept answer must be, byte
//! for byte, the one a fresh read gives.

use crate::common;

use kb_core::config::{DaemonSection, DefaultsSection, KbConfig, KbSection, UiSection};
use kb_core::paths::KbPaths;
use kb_core::storage::actor::{MessageClass, MessageTap};
use kb_core::types::KbName;
use kb_server::KbHandles;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const KBS: [&str; 2] = ["docs", "other"];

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
        // Only what a test does may change a row while it compares.
        reconcile_secs: Some(0),
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    }
}

fn page(title: &str) -> String {
    format!(
        "<!doctype html><html><head><title>{title}</title></head>\
         <body><h1>{title}</h1><p>a page</p></body></html>"
    )
}

struct Daemon {
    tmp: tempfile::TempDir,
    addr: SocketAddr,
    handles: Arc<KbHandles>,
    taps: BTreeMap<&'static str, Arc<MessageTap>>,
    client: reqwest::Client,
}

async fn boot() -> Daemon {
    let tmp = tempfile::tempdir().unwrap();
    let daemon_name = format!(
        "test-desk-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name.clone());
    let mut kb_map = BTreeMap::new();
    let mut taps = BTreeMap::new();
    for kb in KBS {
        let dir = tmp.path().join(kb);
        for rel in ["handoff/a.html", "handoff/b.html", "notes/x.html"] {
            let file = dir.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, page(rel)).unwrap();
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
    let (addr, _task, handles) = kb_server::serve_on_random_port_with_handles(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    for kb in KBS {
        common::wait_docs_listed(addr, kb, 3).await;
    }
    Daemon {
        tmp,
        addr,
        handles,
        taps,
        client: reqwest::Client::new(),
    }
}

/// The desk items of the corpus the test changes, by path.
fn items(desk: &Value) -> BTreeMap<String, Value> {
    let items = desk["items"].as_array().unwrap().iter();
    items
        .filter(|i| i["kb"] == "docs")
        .map(|i| {
            let rel = i["source_relative"].as_str().unwrap();
            (rel.to_string(), i.clone())
        })
        .collect()
}

fn field(items: &BTreeMap<String, Value>, rel: &str, key: &str) -> Value {
    items.get(rel).map(|i| i[key].clone()).unwrap_or_default()
}

impl Daemon {
    fn docs(&self) -> PathBuf {
        self.tmp.path().join("docs")
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    async fn text(&self, path: &str) -> String {
        let resp = self.client.get(self.url(path)).send().await.unwrap();
        assert!(resp.status().is_success(), "GET {path}: {}", resp.status());
        resp.text().await.unwrap()
    }

    /// The answers under test, as sent. `last_index_at` is left out of the
    /// corpus list: it is read every time, and an index run may end between
    /// the two readings.
    async fn answers(&self) -> Vec<String> {
        let kbs = self.text("/api/kbs").await;
        let mut kbs: Value = serde_json::from_str(&kbs).unwrap();
        for kb in kbs.as_array_mut().unwrap() {
            kb.as_object_mut().unwrap().remove("last_index_at");
        }
        vec![
            self.text("/api/desk").await,
            self.text("/api/desk?kb=docs").await,
            kbs.to_string(),
        ]
    }

    fn doc_writes(&self) -> u64 {
        let kbs = self.handles.kbs.values();
        kbs.map(|ctx| ctx.storage.doc_writes() + ctx.storage.first_seen_writes())
            .sum()
    }

    /// How many corpora were asked for the rows of their folder since the last
    /// call.
    fn folder_reads(&self) -> usize {
        let seen = self.taps.values().flat_map(|t| t.take());
        seen.filter(|c| *c == MessageClass::FolderListing).count()
    }

    /// Compare the kept answers with fresh ones, once nothing writes any more.
    async fn check(&self, after: &str) {
        let (first, kept, fresh) = common::poll_until("indexing to be quiet", || async {
            let writes = self.doc_writes();
            tokio::time::sleep(Duration::from_millis(300)).await;
            if self.doc_writes() != writes {
                return None;
            }
            // Whatever the change left behind, then surely from memory.
            let first = self.answers().await;
            self.folder_reads();
            let kept = self.answers().await;
            let reads_kept = self.folder_reads();
            for ctx in self.handles.kbs.values() {
                ctx.storage.forget_kept_rows();
            }
            let fresh = self.answers().await;
            let reads_fresh = self.folder_reads();
            if self.doc_writes() != writes {
                return None;
            }
            assert_eq!(reads_kept, 0, "after {after}: a warm desk reads no rows");
            assert_eq!(reads_fresh, KBS.len(), "after {after}: a fresh one does");
            Some((first, kept, fresh))
        })
        .await;
        assert_eq!(first, fresh, "after {after}");
        assert_eq!(kept, fresh, "after {after}, from memory");
    }

    /// Wait until the desk says so. A change that is missed keeps the desk as
    /// it was, so it ends here.
    async fn shown(
        &self,
        what: &str,
        is_seen: impl Fn(&BTreeMap<String, Value>) -> bool,
    ) -> BTreeMap<String, Value> {
        common::poll_until(&format!("the desk to show {what}"), || async {
            let desk = self.text("/api/desk").await;
            let items = items(&serde_json::from_str(&desk).unwrap());
            is_seen(&items).then_some(items)
        })
        .await
    }

    /// [`Self::shown`], then [`Self::check`].
    async fn after(
        &self,
        what: &str,
        is_seen: impl Fn(&BTreeMap<String, Value>) -> bool,
    ) -> BTreeMap<String, Value> {
        let seen = self.shown(what, is_seen).await;
        self.check(what).await;
        seen
    }

    async fn send(&self, method: reqwest::Method, path: &str, body: Value) {
        let req = self.client.request(method, self.url(path)).json(&body);
        let resp = req.send().await.unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        assert!(status.is_success(), "{path}: {status} {text}");
    }

    async fn post(&self, path: &str, body: Value) {
        self.send(reqwest::Method::POST, path, body).await;
    }
}

/// Put `bytes` at `target` in one step, with this mtime.
fn replace(tmp: &Path, target: &Path, bytes: &str, mtime: SystemTime) {
    let staged = tmp.join("staged.html");
    std::fs::write(&staged, bytes).unwrap();
    let file = std::fs::File::options().write(true).open(&staged).unwrap();
    file.set_modified(mtime).unwrap();
    drop(file);
    std::fs::rename(&staged, target).unwrap();
}

#[tokio::test]
async fn the_kept_desk_is_the_fresh_desk_after_every_change() {
    let _lance_guard = common::atlas_lance_lock().lock().await;
    let d = boot().await;
    let docs = d.docs();
    let id = |items: &BTreeMap<String, Value>, rel: &str| -> String {
        field(items, rel, "id").as_str().unwrap().to_string()
    };

    let seen = d.after("the first two drafts", |i| i.len() == 2).await;
    let (a, b) = (id(&seen, "handoff/a.html"), id(&seen, "handoff/b.html"));

    // Files that change on disk.
    std::fs::write(docs.join("handoff/c.html"), page("third")).unwrap();
    d.after("a new draft", |i| i.len() == 3).await;
    std::fs::write(docs.join("handoff/a.html"), page("edited")).unwrap();
    d.after("an edit", |i| {
        field(i, "handoff/a.html", "title") == "edited"
    })
    .await;
    // The same bytes with another mtime: only the mtime of the row is healed.
    let later = SystemTime::now() + Duration::from_secs(1_000);
    replace(
        d.tmp.path(),
        &docs.join("handoff/b.html"),
        &page("handoff/b.html"),
        later,
    );
    let later = later.duration_since(SystemTime::UNIX_EPOCH).unwrap();
    d.after("a new mtime", |i| {
        field(i, "handoff/b.html", "updated_unix") == later.as_secs()
    })
    .await;
    std::fs::remove_file(docs.join("handoff/c.html")).unwrap();
    d.after("a deleted file", |i| i.len() == 2).await;
    // Not a draft: the desk stays, the count of the corpus does not.
    std::fs::write(docs.join("notes/y.html"), page("a note")).unwrap();
    common::wait_docs_listed(d.addr, "docs", 4).await;
    d.check("a page elsewhere").await;

    // What is not kept: the person's reading and the comments.
    d.post("/api/kb/docs/history/open", json!({"artifact_id": a}))
        .await;
    d.after("a reading", |i| {
        field(i, "handoff/a.html", "read_state") == "in_progress"
    })
    .await;
    d.post(
        &format!("/api/kb/docs/review/{a}/comments"),
        json!({"body": "first", "anchor": {"kind": "file"}, "author": "claude"}),
    )
    .await;
    d.after("a comment", |i| {
        field(i, "handoff/a.html", "comments_open") == 1
    })
    .await;

    // What the daemon changes itself: promote, move, rename, expire, exclude.
    d.send(
        reqwest::Method::PATCH,
        &format!("/api/kb/docs/artifacts/{b}/meta"),
        json!({"tags": ["kept"]}),
    )
    .await;
    d.after("new tags", |i| {
        i.len() == 2 && field(i, "handoff/b.html", "updated_unix") != later.as_secs()
    })
    .await;
    d.post(
        &format!("/api/kb/docs/docs/{a}/move"),
        json!({"to": "notes/a.html"}),
    )
    .await;
    d.after("a promoted draft", |i| {
        i.len() == 1 && i.contains_key("handoff/b.html")
    })
    .await;
    let rename = "/api/kb/docs/folders/rename";
    d.post(rename, json!({"from": "handoff", "to": "shelf"}))
        .await;
    d.after("a renamed folder", |i| i.is_empty()).await;
    d.post(rename, json!({"from": "notes", "to": "handoff"}))
        .await;
    let seen = d
        .after("another folder in its place", |i| i.len() == 3)
        .await;
    let x = id(&seen, "handoff/x.html");
    // `kb desk expire` is this delete.
    let expire = format!("/api/kb/docs/artifacts/{x}?purge=true");
    d.send(reqwest::Method::DELETE, &expire, json!(null)).await;
    d.after("an expired draft", |i| i.len() == 2).await;
    d.post("/api/kb/docs/exclusions", json!({"path": "handoff/y.html"}))
        .await;
    d.after("an excluded draft", |i| i.len() == 1).await;

    let before = d.doc_writes();
    d.post("/api/kb/docs/reindex", json!({})).await;
    common::poll_until("the reindex to store documents", || async {
        (d.doc_writes() > before).then_some(())
    })
    .await;
    d.after("a reindex", |i| i.len() == 1).await;
}

/// The corpus list says when the newest document arrived, also when the list
/// was read before the arrival was recorded.
#[tokio::test]
async fn the_corpus_list_follows_the_newest_arrival() {
    let _lance_guard = common::atlas_lance_lock().lock().await;
    let d = boot().await;
    d.after("the first two drafts", |i| i.len() == 2).await;
    let newest = || async {
        let kbs: Value = serde_json::from_str(&d.text("/api/kbs").await).unwrap();
        let of = |kb: &str| {
            let row = kbs.as_array().unwrap().iter().find(|r| r["name"] == kb);
            row.unwrap()["newest_doc_at"].clone()
        };
        (of("docs"), of("other"))
    };
    let (docs, other) = newest().await;
    let later = docs.as_i64().expect("documents have arrived") + 1_000;
    let kb = KbName::new("docs").unwrap();
    let storage = &d.handles.kbs[&kb].storage;
    storage
        .first_seen_insert_ignore("one-more".into(), later)
        .await
        .unwrap();
    assert_eq!(newest().await, (json!(later), other));
}

/// A change in one corpus leaves the rows of the others where they are.
#[tokio::test]
async fn a_change_rereads_only_its_own_corpus() {
    let _lance_guard = common::atlas_lance_lock().lock().await;
    let d = boot().await;
    d.after("the first two drafts", |i| i.len() == 2).await;
    d.folder_reads();
    std::fs::write(d.docs().join("handoff/c.html"), page("third")).unwrap();
    d.shown("a new draft", |i| i.len() == 3).await;
    let other = d.taps["other"].take();
    assert!(!other.contains(&MessageClass::FolderListing), "{other:?}");
    let docs = d.taps["docs"].take();
    assert!(docs.contains(&MessageClass::FolderListing), "{docs:?}");
}
