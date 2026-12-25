//! The daemon only ever touches corpus files that lie inside the corpus.
//!
//! Boots the in-process daemon over a small corpus and drives the routes that
//! take a path, a folder or a row whose file may have been swapped for a
//! link: quarantine restore, move, folder rename, capture, notes, purge,
//! content replace, metadata edit. Also the neighbouring rules that keep one
//! document's comments, attachments and snapshots away from another's.
#![cfg(unix)]

mod common;

use kb_core::config::{DaemonSection, DefaultsSection, KbConfig, KbSection, UiSection};
use kb_core::ids::ArtifactId;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

struct Stack {
    tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
    client: reqwest::Client,
    paths: KbPaths,
}

fn html(title: &str) -> String {
    format!("<!doctype html><html><head><title>{title}</title></head><body><h1>{title}</h1></body></html>")
}

fn id_of(rel: &str) -> String {
    ArtifactId::from_path(rel).as_str().to_string()
}

async fn boot(files: &[(&str, &[u8])]) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let corpus = tmp.path().join("corpus");
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::create_dir_all(tmp.path().join("outside")).unwrap();
    for (rel, bytes) in files {
        let abs = corpus.join(rel);
        std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
        std::fs::write(abs, bytes).unwrap();
    }
    let section = KbSection {
        path: corpus,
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
        versions: Some("index".to_string()),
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
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        kb: BTreeMap::from([(KbName::new("smoke").unwrap(), section)]),
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    Stack {
        tmp,
        addr,
        client: reqwest::Client::new(),
        paths,
    }
}

impl Stack {
    fn corpus(&self) -> PathBuf {
        self.tmp.path().join("corpus")
    }

    fn outside(&self) -> PathBuf {
        self.tmp.path().join("outside")
    }

    fn outside_entries(&self) -> usize {
        std::fs::read_dir(self.outside()).unwrap().count()
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    async fn send(&self, method: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut req = self.client.request(method, self.url(path));
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status().as_u16();
        (status, resp.json().await.unwrap_or_default())
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.send(Method::POST, path, Some(body)).await
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        self.send(Method::GET, path, None).await
    }

    async fn upload(&self, method: Method, path: &str, name: &str, bytes: Vec<u8>) -> (u16, Value) {
        let form = reqwest::multipart::Form::new().part(
            "files",
            reqwest::multipart::Part::bytes(bytes).file_name(name.to_string()),
        );
        let resp = self
            .client
            .request(method, self.url(path))
            .multipart(form)
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        (status, resp.json().await.unwrap_or_default())
    }

    /// Source-relative path (or the raw path, when there is none) of every row.
    async fn rows(&self) -> Vec<String> {
        let (status, body) = self.get("/api/kb/smoke/docs?limit=200").await;
        assert_eq!(status, 200, "{body}");
        body.as_array()
            .unwrap()
            .iter()
            .map(|d| {
                d["source_relative"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or(d["path"].as_str())
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }

    /// The path on the open error row for the file called `name`, if any.
    async fn error_path(&self, name: &str) -> Option<String> {
        let (_, errors) = self.get("/api/kb/smoke/errors").await;
        errors
            .as_array()?
            .iter()
            .filter_map(|e| e["path"].as_str())
            .find(|p| p.ends_with(name))
            .map(str::to_string)
    }

    async fn wait_indexed(&self, rel: &str) {
        common::poll_until(&format!("{rel} indexed"), || async move {
            self.rows().await.iter().any(|r| r == rel).then_some(())
        })
        .await
    }

    /// Everything queued before this call has been handled once it returns:
    /// ingest is one FIFO queue per kb, and this file goes in last.
    async fn fence(&self, name: &str) {
        std::fs::write(self.corpus().join(name), html(name)).unwrap();
        self.wait_indexed(name).await;
    }

    async fn comment(&self, artifact: &str, body: &str, attachments: &[&str]) -> (u16, String) {
        let (status, c) = self
            .post(
                &format!("/api/kb/smoke/review/{artifact}/comments"),
                json!({
                    "body": body,
                    "anchor": {"kind": "file"},
                    "author": "you",
                    "attachment_ids": attachments,
                }),
            )
            .await;
        (status, c["id"].as_str().unwrap_or_default().to_string())
    }

    async fn stage(&self, artifact: &str) -> String {
        let (status, staged) = self
            .upload(
                Method::POST,
                &format!("/api/kb/smoke/review/{artifact}/attachments"),
                "note.txt",
                b"attached text\n".to_vec(),
            )
            .await;
        assert_eq!(status, 201, "{staged}");
        staged[0]["id"].as_str().unwrap().to_string()
    }

    async fn blob_status(&self, artifact: &str, aid: &str, query: &str) -> u16 {
        self.client
            .get(self.url(&format!(
                "/api/kb/smoke/review/{artifact}/attachments/{aid}{query}"
            )))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }
}

/// S3-2. Restore retries a file the indexer failed on. It is not a way to
/// index a path of the caller's choosing, and even a listed path is not
/// followed out of the corpus.
#[tokio::test]
async fn quarantine_restore_only_retries_a_listed_corpus_file() {
    let good = html("Good");
    let broken = &b"<p>\xff\xfe"[..];
    let s = boot(&[("good.html", good.as_bytes()), ("bad.html", broken)]).await;
    s.wait_indexed("good.html").await;
    let secret = s.outside().join("secret.html");
    std::fs::write(&secret, html("Secret")).unwrap();

    let bad_path =
        common::poll_until("an open error for bad.html", || s.error_path("bad.html")).await;

    let restore = "/api/kb/smoke/quarantine/restore";
    for unlisted in [
        secret.clone(),
        s.corpus().join("good.html"),
        s.corpus().join("../outside/secret.html"),
    ] {
        let (status, body) = s.post(restore, json!({"path": unlisted})).await;
        assert_eq!(status, 404, "{unlisted:?}: {body}");
    }

    // The listed one is accepted. The retry fails again, on the same file.
    let (status, body) = s.post(restore, json!({"path": bad_path})).await;
    assert_eq!(status, 200, "{body}");
    assert!(body["errors_cleared"].as_u64().unwrap() >= 1, "{body}");
    common::poll_until("the retry to fail again", || s.error_path("bad.html")).await;

    // Swapped for a link that leads out, the path is still listed, but what
    // it leads to is not indexed.
    std::fs::remove_file(s.corpus().join("bad.html")).unwrap();
    symlink(&secret, s.corpus().join("bad.html")).unwrap();
    let _ = s.post(restore, json!({"path": bad_path})).await;
    s.fence("fence.html").await;
    let mut rows = s.rows().await;
    rows.sort();
    assert_eq!(rows, ["fence.html", "good.html"]);
}

/// S3-2. A row whose file now lies outside the corpus is left alone by every
/// handler that would read, edit, replace or remove it.
#[tokio::test]
async fn a_row_that_leads_outside_is_never_edited_replaced_or_removed() {
    let doc = html("Doc");
    let note = "---\nkb-category: note\n---\n- [ ] task\n";
    let s = boot(&[
        ("sub/doc.html", doc.as_bytes()),
        ("sub/note.md", note.as_bytes()),
    ])
    .await;
    s.wait_indexed("sub/doc.html").await;
    common::poll_until("the note", || async {
        let (_, v) = s.get("/api/kb/smoke/notes").await;
        (v["notes"].as_array()?.len() == 1).then_some(())
    })
    .await;

    // The folder is swapped for a link: both rows' stored paths now lead out.
    std::fs::write(s.outside().join("doc.html"), &doc).unwrap();
    std::fs::write(s.outside().join("note.md"), note).unwrap();
    std::fs::rename(s.corpus().join("sub"), s.tmp.path().join("old")).unwrap();
    symlink(s.outside(), s.corpus().join("sub")).unwrap();

    let doc_url = format!("/api/kb/smoke/artifacts/{}", id_of("sub/doc.html"));
    let note_url = format!("/api/kb/smoke/notes/{}", id_of("sub/note.md"));
    let refused = [
        s.get(&format!("/api/kb/smoke/artifact/{}", id_of("sub/doc.html")))
            .await,
        s.send(Method::DELETE, &format!("{doc_url}?purge=true"), None)
            .await,
        s.send(Method::DELETE, &doc_url, None).await,
        s.send(
            Method::PATCH,
            &format!("{doc_url}/meta"),
            Some(json!({"category": "x"})),
        )
        .await,
        s.upload(
            Method::PUT,
            &format!("{doc_url}/content"),
            "doc.html",
            html("New").into_bytes(),
        )
        .await,
        s.get(&note_url).await,
        s.send(Method::PATCH, &note_url, Some(json!({"title": "x"})))
            .await,
        s.post(
            &format!("{note_url}/toggle"),
            json!({"index": 0, "on": true}),
        )
        .await,
        s.post(&format!("{note_url}/tasks"), json!({"text": "x"}))
            .await,
        s.send(Method::DELETE, &note_url, None).await,
    ];
    for (i, (status, body)) in refused.iter().enumerate() {
        assert_eq!(*status, 404, "request {i}: {body}");
        assert!(
            body["detail"]
                .as_str()
                .unwrap()
                .contains("outside the corpus folder"),
            "request {i} must be refused for where the file is: {body}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(s.outside().join("doc.html")).unwrap(),
        doc
    );
    assert_eq!(
        std::fs::read_to_string(s.outside().join("note.md")).unwrap(),
        note
    );
}

/// S3-3, S3-15. A move creates only files the kb would index, under names no
/// other tool obeys, and reports the id the indexer will use.
#[tokio::test]
async fn move_refuses_hidden_unindexed_and_escaping_targets() {
    let a = html("A");
    let s = boot(&[("a.html", a.as_bytes()), ("dir/b.html", a.as_bytes())]).await;
    s.wait_indexed("a.html").await;
    s.wait_indexed("dir/b.html").await;

    let mv = format!("/api/kb/smoke/docs/{}/move", id_of("a.html"));
    for to in [
        ".git/config",
        "a/.hidden/x.html",
        "x.sh",
        "x",
        "../x.html",
        "/abs/x.html",
        "folder/",
    ] {
        let (status, body) = s.post(&mv, json!({ "to": to })).await;
        assert_eq!(status, 400, "{to}: {body}");
    }
    assert!(s.corpus().join("a.html").is_file());
    assert!(!s.corpus().join(".git").exists());

    let rename = "/api/kb/smoke/folders/rename";
    for to in [".git", "ok/.hidden", "../dir2", "/abs"] {
        let (status, body) = s.post(rename, json!({"from": "dir", "to": to})).await;
        assert_eq!(status, 400, "{to}: {body}");
    }
    assert!(s.corpus().join("dir/b.html").is_file());

    let (status, body) = s.post(&mv, json!({"to": "archive//./a.html"})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["new_source_rel"], "archive/a.html");
    assert_eq!(body["new_id"], id_of("archive/a.html"));
    assert!(s.corpus().join("archive/a.html").is_file());
    let (status, body) = s
        .post(rename, json!({"from": "dir", "to": "kept/dir"}))
        .await;
    assert_eq!(status, 200, "{body}");
    s.fence("fence.html").await;
    let mut rows = s.rows().await;
    rows.sort();
    assert_eq!(
        rows,
        ["archive/a.html", "fence.html", "kept/dir/b.html"],
        "no second row under another id"
    );
}

/// S3-11. Comments stored under the target's id belong to another document;
/// the move is refused and both sets stay where they are.
#[tokio::test]
async fn move_onto_an_id_that_holds_comments_is_a_conflict() {
    let a = html("A");
    let s = boot(&[("a.html", a.as_bytes())]).await;
    s.wait_indexed("a.html").await;
    let (mine, theirs) = (id_of("a.html"), id_of("taken.html"));
    assert_eq!(s.comment(&mine, "mine", &[]).await.0, 201);
    let kept = json!({
        "schema": "kb-comments/1",
        "artifact": {"id": theirs, "title": "Taken", "kb": "smoke", "tags": [], "pages": []},
        "generatedAt": "2026-05-14T10:00:00Z",
        "comments": [{
            "id": "c_theirs", "status": "open", "file": theirs, "fileLabel": "main",
            "anchor": {"kind": "file"}, "author": "you", "body": "theirs",
            "createdAt": "2026-05-14T10:00:00Z", "editedAt": null, "replies": [],
        }],
    });
    let import = format!("/api/kb/smoke/review/{theirs}/import");
    let (status, body) = s.post(&import, kept).await;
    assert!(status < 300, "{status}: {body}");

    let mv = format!("/api/kb/smoke/docs/{mine}/move");
    let (status, body) = s.post(&mv, json!({"to": "taken.html"})).await;
    assert_eq!(status, 409, "{body}");
    assert!(s.corpus().join("a.html").is_file());
    for (id, want) in [(&mine, "mine"), (&theirs, "theirs")] {
        let (_, review) = s.get(&format!("/api/kb/smoke/review/{id}")).await;
        assert_eq!(review["comments"][0]["body"], want, "{review}");
    }

    // A free target still carries the comments along.
    let (status, body) = s.post(&mv, json!({"to": "free.html"})).await;
    assert_eq!(status, 200, "{body}");
    let (_, review) = s
        .get(&format!("/api/kb/smoke/review/{}", id_of("free.html")))
        .await;
    assert_eq!(review["comments"][0]["body"], "mine", "{review}");
}

/// S3-6. Links that appear in a watched corpus are not indexed, and the
/// exclusions route does not index what it was never asked to exclude.
#[tokio::test]
async fn links_and_never_excluded_paths_are_not_indexed() {
    let a = html("A");
    let s = boot(&[("a.html", a.as_bytes())]).await;
    s.wait_indexed("a.html").await;
    std::fs::write(s.outside().join("secret.html"), html("Secret")).unwrap();
    symlink(
        s.outside().join("secret.html"),
        s.corpus().join("link.html"),
    )
    .unwrap();
    symlink(s.outside(), s.corpus().join("linked")).unwrap();
    // Written through the link, so it lands outside and must stay unseen.
    std::fs::write(s.corpus().join("linked/later.html"), html("Later")).unwrap();
    std::fs::write(s.corpus().join("app.env"), "TOKEN=x\n").unwrap();

    for rel in ["app.env", "link.html", "linked%2Fsecret.html"] {
        let (status, body) = s
            .send(
                Method::DELETE,
                &format!("/api/kb/smoke/exclusions/{rel}"),
                None,
            )
            .await;
        assert_eq!(status, 200, "{rel}: {body}");
        assert_eq!(body["was_excluded"], false, "{rel}");
    }
    s.fence("fence.html").await;
    let mut rows = s.rows().await;
    rows.sort();
    assert_eq!(rows, ["a.html", "fence.html"]);
}

/// S3-7. New files land inside the corpus or not at all.
#[tokio::test]
async fn capture_and_notes_refuse_a_folder_that_leads_outside() {
    let s = boot(&[]).await;
    symlink(s.outside(), s.corpus().join("capture")).unwrap();
    symlink(s.outside(), s.corpus().join("handoff")).unwrap();
    symlink(s.outside(), s.corpus().join("linked")).unwrap();

    let (status, body) = s
        .upload(
            Method::POST,
            "/api/kb/smoke/capture",
            "draft.md",
            b"# Draft\n".to_vec(),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    let form = reqwest::multipart::Form::new()
        .text("name", "draft")
        .text("text", "# Draft\n");
    let resp = s
        .client
        .post(s.url("/api/kb/smoke/desk"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    for folder in [
        "linked",
        "linked/deeper",
        ".git",
        "ok/.hidden",
        "../outside",
    ] {
        for notepad in [false, true] {
            let (status, body) = s
                .post(
                    "/api/kb/smoke/notes",
                    json!({"folder": folder, "title": "T", "notepad": notepad}),
                )
                .await;
            assert_eq!(status, 400, "{folder}: {body}");
        }
    }
    assert_eq!(s.outside_entries(), 0);
    assert!(!s.corpus().join(".git").exists());

    // An ordinary folder still works, new or not, and so does the root.
    for folder in ["ideas/new", "ideas", ""] {
        let (status, body) = s
            .post(
                "/api/kb/smoke/notes",
                json!({"folder": folder, "title": "T"}),
            )
            .await;
        assert_eq!(status, 201, "{folder:?}: {body}");
        assert!(s.corpus().join(body["path"].as_str().unwrap()).is_file());
    }
    std::fs::remove_file(s.corpus().join("capture")).unwrap();
    let (status, body) = s
        .upload(
            Method::POST,
            "/api/kb/smoke/capture",
            "draft.md",
            b"# Draft\n".to_vec(),
        )
        .await;
    assert_eq!(status, 201, "{body}");
}

/// S3-10. An attachment keeps the owner it was given, and one whose owner is
/// gone is not served.
#[tokio::test]
async fn attachments_have_one_owner_and_orphans_are_not_served() {
    let page = html("A");
    let s = boot(&[("a.html", page.as_bytes())]).await;
    s.wait_indexed("a.html").await;
    let art = &id_of("a.html");
    let aid = s.stage(art).await;
    let (status, was_public) = s.comment(art, "with a file", &[&aid]).await;
    assert_eq!(status, 201);
    let (_, other) = s.comment(art, "public", &[]).await;
    assert_eq!(s.blob_status(art, &aid, "").await, 200);

    let base = format!("/api/kb/smoke/review/{art}/comments");
    let (status, body) = s
        .send(
            Method::PATCH,
            &format!("{base}/{was_public}/meta"),
            Some(json!({"private": true})),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    // Neither a public reply nor a new public comment can take it over.
    let reply = json!({"author": "claude", "body": "r", "attachment_ids": [&aid]});
    let (status, body) = s.post(&format!("{base}/{other}/replies"), reply).await;
    assert_eq!(status, 400, "{body}");
    assert!(
        !body.to_string().to_lowercase().contains("private"),
        "the refusal must not say why: {body}"
    );
    assert_eq!(s.comment(art, "again", &[&aid]).await.0, 400);
    assert_eq!(s.blob_status(art, &aid, "").await, 404);
    assert_eq!(s.blob_status(art, &aid, "?visibility=all").await, 200);

    // The comments go, the blobs stay (what a partial clean-up leaves).
    let staged = s.stage(art).await;
    let review = s.paths.kb_review_file(&KbName::new("smoke").unwrap(), art);
    std::fs::remove_file(review).unwrap();
    for query in ["", "?visibility=all"] {
        assert_eq!(s.blob_status(art, &aid, query).await, 404, "{query:?}");
    }
    assert_eq!(
        s.blob_status(art, &staged, "").await,
        200,
        "a staged upload still previews before its comment exists"
    );
}

/// S3-16. A metadata value is one line. A line break would add fields the
/// route promises never to touch.
#[tokio::test]
async fn metadata_values_with_line_breaks_are_refused() {
    let src = "---\ntitle: T\n---\n# T\n";
    let s = boot(&[("t.md", src.as_bytes())]).await;
    s.wait_indexed("t.md").await;
    let meta = format!("/api/kb/smoke/artifacts/{}/meta", id_of("t.md"));
    for bad in [
        json!({"category": "x\nkb-salience: 1"}),
        json!({"category": "x\r---"}),
        json!({"tags": ["ok", "a\nkb-global: true"]}),
    ] {
        let (status, body) = s.send(Method::PATCH, &meta, Some(bad.clone())).await;
        assert_eq!(status, 400, "{bad}: {body}");
    }
    let path = s.corpus().join("t.md");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), src);

    let good = json!({"category": " research ", "tags": ["one two"]});
    let (status, body) = s.send(Method::PATCH, &meta, Some(good)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "---\ntitle: T\nkb-tags: one-two\nkb-category: research\n---\n# T\n"
    );
}

/// S3-17. A snapshot ref names a row number. It opens only the snapshots of
/// the document in the URL.
#[tokio::test]
async fn a_snapshot_is_readable_only_through_its_own_document() {
    let (a, b) = (html("Alpha words"), html("Beta words"));
    let s = boot(&[("a.html", a.as_bytes()), ("b.html", b.as_bytes())]).await;
    let snapshot = common::poll_until("a snapshot of a.html", || async {
        let (_, v) = s
            .get(&format!(
                "/api/kb/smoke/artifacts/{}/versions",
                id_of("a.html")
            ))
            .await;
        v["versions"]
            .as_array()?
            .iter()
            .filter_map(|e| e["ref"].as_str())
            .find(|r| r.starts_with("index:"))
            .map(str::to_string)
    })
    .await;
    s.wait_indexed("b.html").await;

    let diff = |rel: &str, mode: &str| {
        format!(
            "/api/kb/smoke/artifacts/{}/diff?mode={mode}&from={snapshot}&to=WORKING",
            id_of(rel)
        )
    };
    for mode in ["raw", "text"] {
        let (status, body) = s.get(&diff("a.html", mode)).await;
        assert_eq!(status, 200, "{mode}: {body}");
        let (status, body) = s.get(&diff("b.html", mode)).await;
        assert_eq!(status, 400, "{mode}: {body}");
        assert!(!body.to_string().contains("Alpha"), "{body}");
    }
}
