//! `/api/kb/{kb}/ebook`, `/api/ebook` and `/api/ebooks`: what a target names,
//! what the routes answer, books from lists and of what is new, the send to
//! Folio and the task that sends again, against a local server that stands in
//! for Folio.

mod common;

use kb_core::config::KbConfig;
use kb_core::ids::ArtifactId;
use kb_core::paths::KbPaths;
use kb_server::books::{Keeper, Rhythm};
use kb_server::KbHandles;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::Instant;

const TOKEN: &str = "folio-import-token-4417";
const SHELF: &str = "https://folio.example.com/books/abc";

const FILES: &[(&str, &str)] = &[
    (
        "faro/ebook.toml",
        "title = \"Il faro spento\"\nauthor = \"Serena Bianchi\"\nlanguage = \"it\"\n\
         category = \"fiction/sf\"\n",
    ),
    (
        "faro/01-partenza.md",
        "# La partenza\n\nElmer lasciò il porto all'alba, sulla barca della Acme.\n",
    ),
    (
        "faro/02-ritorno.md",
        "# Il ritorno\n\nEgon vide la luce del faro e capì che qualcuno era tornato.\n",
    ),
    ("viaggio.md", "# Appunti di viaggio\n\nUna pagina sola.\n"),
    ("viaggio/uno.md", "# Prima tappa\n\nIl treno partì tardi.\n"),
    (
        "carte/mappa-vecchia.md",
        "# La mappa vecchia\n\nIl nord era in basso.\n",
    ),
    ("nord/diario.md", "# Diario del nord\n\nNeve.\n"),
    ("sud/diario.md", "# Diario del sud\n\nSole.\n"),
    ("raccolta/prima/a.md", "# Dentro\n\nUn testo.\n"),
    ("rotto/a.md", "# Un testo\n\nIntero.\n"),
    ("rotto/ebook.toml", "titolo = \"Sbagliato\"\n"),
];

struct Stack {
    tmp: tempfile::TempDir,
    addr: SocketAddr,
    client: reqwest::Client,
    handles: Arc<KbHandles>,
}

/// A daemon over [`FILES`] with `ebook` as its `[ebook]` section.
async fn boot(ebook: &str) -> Stack {
    boot_beside(ebook, &[]).await
}

/// The same, with a second kb `lavoro` that holds `beside`, when there is any.
async fn boot_beside(ebook: &str, beside: &[(&str, &str)]) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let corpus = tmp.path().join("corpus");
    for (rel, text) in FILES {
        let file = corpus.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let work = tmp.path().join("work");
    for (rel, text) in beside {
        let file = work.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let second = if beside.is_empty() {
        String::new()
    } else {
        format!("[kb.lavoro]\npath = {work:?}\n")
    };
    let name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let cfg = KbConfig::from_toml_str(&format!(
        "[daemon]\nname = {name:?}\n\
         [defaults]\ndisable_embedder_fallback = true\n\
         [ebook]\n{ebook}\n\
         [kb.libri]\npath = {corpus:?}\n\
         [kb.libri.outbound]\n\
         redactions = [{{ pattern = \"Acme\", replacement = \"un cliente\" }}]\n{second}"
    ))
    .unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), name);
    let (addr, _task, handles) = kb_server::serve_on_random_port_with_handles(cfg, paths)
        .await
        .expect("serve");
    let documents = FILES.iter().filter(|(rel, _)| rel.ends_with(".md")).count();
    common::wait_docs_listed(addr, "libri", documents).await;
    if !beside.is_empty() {
        // Notes have a list of their own.
        let listed = beside
            .iter()
            .filter(|(_, text)| !text.contains("category: note"));
        common::wait_docs_listed(addr, "lavoro", listed.count()).await;
    }
    Stack {
        tmp,
        addr,
        client: reqwest::Client::new(),
        handles,
    }
}

impl Stack {
    async fn get(&self, route: &str, target: &str) -> reqwest::Response {
        self.client
            .get(format!("http://{}/api/kb/libri/{route}", self.addr))
            .query(&[("target", target)])
            .send()
            .await
            .unwrap()
    }

    /// The paths of the chapters `target` stands for.
    async fn chapters(&self, target: &str) -> Vec<String> {
        let resp = self.get("ebook/plan", target).await;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap();
        assert_eq!(status, 200, "{target}: {body}");
        body["plan"]["chapters"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["path"].as_str().unwrap().to_string())
            .collect()
    }

    async fn send(&self, body: Value) -> (u16, Value) {
        let resp = self
            .client
            .post(format!("http://{}/api/kb/libri/ebook/send", self.addr))
            .header("X-Requested-By", "kb-cli")
            .json(&body)
            .send()
            .await
            .unwrap();
        (resp.status().as_u16(), resp.json().await.unwrap())
    }

    /// Any other request; the body is `null` when there is none.
    async fn ask(&self, method: &str, route: &str, body: Value) -> (u16, Value) {
        let resp = self
            .client
            .request(
                method.parse().unwrap(),
                format!("http://{}/api/{route}", self.addr),
            )
            .header("X-Requested-By", "kb-cli")
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// The one book that was sent, as the list of them shows it.
    async fn kept(&self) -> Value {
        let (status, body) = self.ask("GET", "ebooks", Value::Null).await;
        assert_eq!(status, 200, "{body}");
        let books = body["books"].as_array().unwrap();
        assert_eq!(books.len(), 1, "{body}");
        books[0].clone()
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.tmp.path().join("corpus").join(rel), text).unwrap();
    }

    /// A reading list with these documents, each with its note, and its
    /// address in `/api/ebook`.
    async fn list(&self, kb: &str, head: Value, entries: &[(&str, &str)]) -> String {
        let (status, list) = self.ask("POST", &format!("kb/{kb}/lists"), head).await;
        assert_eq!(status, 201, "{list}");
        let id = list["id"].as_str().unwrap().to_string();
        for (path, note) in entries {
            let entry = json!({ "path": path, "note": note });
            let route = format!("kb/{kb}/lists/{id}/entries");
            let (status, answer) = self.ask("POST", &route, entry).await;
            assert_eq!(status, 201, "{answer}");
        }
        format!("{kb}/{id}")
    }
}

/// Part, kb and path of each chapter.
fn table(preview: &Value) -> Vec<(String, String, String)> {
    let word = |chapter: &Value, key: &str| chapter[key].as_str().unwrap_or("").to_string();
    preview["plan"]["chapters"]
        .as_array()
        .unwrap_or_else(|| panic!("no plan: {preview}"))
        .iter()
        .map(|c| (word(c, "part"), word(c, "kb"), word(c, "path")))
        .collect()
}

fn row(part: &str, kb: &str, path: &str) -> (String, String, String) {
    (part.into(), kb.into(), path.into())
}

async fn refusal(resp: reqwest::Response) -> (u16, String) {
    assert_eq!(
        resp.headers()["content-type"],
        "application/problem+json",
        "{}",
        resp.status()
    );
    let status = resp.status().as_u16();
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["status"], status);
    (status, body["detail"].as_str().unwrap().to_string())
}

/// The text of every page of the EPUB.
fn text_of(epub: &[u8]) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(epub)).expect("a zip");
    let mut text = String::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).unwrap();
        if entry.name().unwrap().ends_with("html") {
            entry.read_to_string(&mut text).unwrap();
        }
    }
    text
}

fn assert_is_epub(bytes: &[u8]) {
    assert!(bytes.starts_with(b"PK\x03\x04"));
    let mark = b"mimetypeapplication/epub+zip";
    assert!(bytes[..100].windows(mark.len()).any(|w| w == mark));
}

// ----------------------------------------------------------------- targets

#[tokio::test]
async fn a_target_is_an_id_a_path_a_folder_or_a_unique_file_name() {
    let st = boot("").await;
    let id = ArtifactId::from_path("viaggio.md").as_str().to_string();
    let cases: &[(&str, &[&str])] = &[
        (&id, &["viaggio.md"]),
        ("viaggio.md", &["viaggio.md"]),
        ("/viaggio.md", &["viaggio.md"]),
        ("faro", &["faro/01-partenza.md", "faro/02-ritorno.md"]),
        ("faro/", &["faro/01-partenza.md", "faro/02-ritorno.md"]),
        // The folder, although a document next to it has the same name.
        ("viaggio", &["viaggio/uno.md"]),
        ("viaggio/", &["viaggio/uno.md"]),
        ("mappa-vecchia.md", &["carte/mappa-vecchia.md"]),
        ("/", &["viaggio.md"]),
    ];
    for (target, chapters) in cases {
        assert_eq!(st.chapters(target).await, *chapters, "{target}");
    }
}

#[tokio::test]
async fn an_unknown_or_ambiguous_target_is_refused_with_the_reason() {
    let st = boot("").await;
    for target in [
        "niente",
        "niente/",
        "viaggio.md/",
        "../fuori",
        "vecchia.md",
        "000000000000",
    ] {
        let (status, why) = refusal(st.get("ebook/plan", target).await).await;
        assert_eq!(status, 404, "{target}: {why}");
        assert!(why.contains(target), "{why}");
    }
    let (status, why) = refusal(st.get("ebook/plan", "diario.md").await).await;
    assert_eq!(status, 400, "{why}");
    for path in ["nord/diario.md", "sud/diario.md"] {
        assert!(why.contains(path), "{why}");
    }
    let (status, _) = refusal(st.get("ebook/plan", " ").await).await;
    assert_eq!(status, 400);
    let resp = reqwest::get(format!(
        "http://{}/api/kb/altra/ebook/plan?target=faro",
        st.addr
    ))
    .await
    .unwrap();
    assert_eq!(refusal(resp).await.0, 404, "an unknown kb");
}

/// What cannot be a book is the caller's to fix, on every route.
#[tokio::test]
async fn a_folder_without_documents_and_a_bad_manifest_are_bad_requests() {
    let st = boot("").await;
    // Known by its manifest alone: a folder, but not a book.
    let empty = st.tmp.path().join("corpus/vuota");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::write(empty.join("ebook.toml"), "title = \"Niente\"\n").unwrap();
    for route in ["ebook/plan", "ebook"] {
        let (status, why) = refusal(st.get(route, "raccolta").await).await;
        assert_eq!(status, 400, "{why}");
        assert!(why.contains("prima"), "names the sub-folder: {why}");
        let (status, why) = refusal(st.get(route, "rotto").await).await;
        assert_eq!(status, 400, "{why}");
        assert!(why.contains("titolo"), "names the key: {why}");
        let (status, why) = refusal(st.get(route, "vuota").await).await;
        assert_eq!(status, 400, "{why}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_document_swapped_for_a_link_out_of_the_corpus_is_not_read() {
    let st = boot("").await;
    let outside = st.tmp.path().join("fuori.md");
    std::fs::write(&outside, "# Privato\n\nNon per il libro.\n").unwrap();
    let inside = st.tmp.path().join("corpus/carte/mappa-vecchia.md");
    std::fs::remove_file(&inside).unwrap();
    std::os::unix::fs::symlink(&outside, &inside).unwrap();
    let (status, _) = refusal(st.get("ebook", "carte/mappa-vecchia.md").await).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn a_note_can_be_a_book() {
    let st = boot("").await;
    std::fs::write(
        st.tmp.path().join("corpus/promemoria.md"),
        "---\ntitle: Promemoria\nkb-category: note\n---\n# Promemoria\n\nChiamare Egon.\n",
    )
    .unwrap();
    common::poll_until("the note's plan", || async {
        let resp = st.get("ebook/plan", "promemoria.md").await;
        (resp.status() == 200).then_some(())
    })
    .await;
    assert_eq!(st.chapters("promemoria.md").await, ["promemoria.md"]);
}

// ------------------------------------------------------------------ the book

#[tokio::test]
async fn the_plan_describes_the_book_and_the_download_is_that_book() {
    let st = boot("").await;
    let body: Value = st
        .get("ebook/plan", "faro")
        .await
        .json()
        .await
        .expect("json");
    assert_eq!(body["folio"], false);
    assert_eq!(body["plan"]["title"], "Il faro spento");
    assert_eq!(body["plan"]["author"], "Serena Bianchi");
    assert_eq!(body["plan"]["manifest"], "faro/ebook.toml");

    let resp = st.get("ebook", "faro").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "application/epub+zip");
    assert_eq!(resp.headers()["cache-control"], "no-store");
    let disposition = resp.headers()["content-disposition"].to_str().unwrap();
    assert!(
        disposition.starts_with("attachment; filename=\"Il faro spento - Serena Bianchi.epub\""),
        "{disposition}"
    );
    let epub = resp.bytes().await.unwrap();
    assert_is_epub(&epub);
    let text = text_of(&epub);
    assert!(text.contains("Elmer") && text.contains("Egon"), "{text}");
}

/// The caller is on loopback, where other routes show the document as it is.
#[tokio::test]
async fn the_outbound_rules_apply_to_a_book_on_loopback_too() {
    let st = boot("").await;
    let epub = st.get("ebook", "faro").await.bytes().await.unwrap();
    let text = text_of(&epub);
    assert!(text.contains("un cliente"), "{text}");
    assert!(!text.contains("Acme"), "{text}");
}

#[tokio::test]
async fn the_configured_author_and_language_fill_what_is_missing() {
    let st = boot("author = \"Elmer\"\nlanguage = \"it\"").await;
    let body: Value = st
        .get("ebook/plan", "nord/diario.md")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(body["plan"]["author"], "Elmer");
    assert_eq!(body["plan"]["language"], "it");
    let body: Value = st.get("ebook/plan", "faro").await.json().await.unwrap();
    assert_eq!(body["plan"]["author"], "Serena Bianchi", "its own author");
}

#[tokio::test]
async fn the_starter_manifest_is_toml_with_the_chapters() {
    let st = boot("").await;
    let resp = st.get("ebook/manifest", "faro").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.headers()["content-type"],
        "application/toml; charset=utf-8"
    );
    let text = resp.text().await.unwrap();
    assert!(text.contains("Il faro spento"), "{text}");
    assert!(text.contains("01-partenza"), "{text}");
}

// --------------------------------------------------------------------- Folio

/// One request the stand-in received.
struct Call {
    method: String,
    path: String,
    query: String,
    authorization: String,
    content_type: String,
    body: Vec<u8>,
}

struct Folio {
    url: String,
    calls: Arc<Mutex<Vec<Call>>>,
}

/// A Folio that answers every request with `status` and `body`; a redirect
/// points back at itself, so a followed one would be a second call.
async fn folio(status: u16, body: String) -> Folio {
    let calls: Arc<Mutex<Vec<Call>>> = Arc::default();
    let seen = calls.clone();
    let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
        let (seen, body) = (seen.clone(), body.clone());
        async move {
            let (parts, sent) = req.into_parts();
            let header = |name: &str| {
                let value = parts.headers.get(name);
                value.map_or("", |v| v.to_str().unwrap()).to_string()
            };
            let call = Call {
                method: parts.method.to_string(),
                path: parts.uri.path().to_string(),
                query: parts.uri.query().unwrap_or_default().to_string(),
                authorization: header("authorization"),
                content_type: header("content-type"),
                body: axum::body::to_bytes(sent, usize::MAX)
                    .await
                    .unwrap()
                    .to_vec(),
            };
            seen.lock().unwrap().push(call);
            axum::http::Response::builder()
                .status(status)
                .header("location", "/elsewhere")
                .body(axum::body::Body::from(body))
                .unwrap()
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Folio { url, calls }
}

/// A token file in a folder of its own, and the `[ebook]` keys that name it.
fn keys(folio_url: &str, token: &str) -> (tempfile::TempDir, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("folio-token");
    std::fs::write(&file, token).unwrap();
    let keys = format!("folio_url = \"{folio_url}\"\nfolio_token_file = {file:?}");
    (dir, file, keys)
}

fn taken(status: &str, kindle: Value) -> String {
    json!({
        "status": status,
        "book": { "public_id": "abc", "title": "Il faro spento", "url": SHELF },
        "kindle": kindle,
    })
    .to_string()
}

#[tokio::test]
async fn a_new_book_reaches_folio_as_an_epub_under_its_own_key() {
    let folio = folio(201, taken("created", Value::Null)).await;
    // A slash after the address and a second line in the file change nothing.
    let (_dir, token_file, keys) = keys(
        &format!("{}/", folio.url),
        &format!("{TOKEN} \nmade in May\n"),
    );
    let st = boot(&keys).await;
    let preview: Value = st.get("ebook/plan", "faro").await.json().await.unwrap();
    assert_eq!(preview["folio"], true);

    let (status, body) = st.send(json!({ "target": "faro" })).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        json!({
            "status": "created",
            "title": "Il faro spento",
            "url": SHELF,
            "kindle": null,
            "keep": false,
            "notes": [],
        })
    );

    // The token is read again at each send.
    std::fs::write(&token_file, "a-newer-token\n").unwrap();
    assert_eq!(st.send(json!({ "target": "faro" })).await.0, 200);

    let calls = folio.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    let call = &calls[0];
    let key = preview["plan"]["identifier"]
        .as_str()
        .unwrap()
        .strip_prefix("urn:uuid:")
        .unwrap();
    assert_eq!(key.len(), 36);
    assert_eq!(call.method, "PUT");
    assert_eq!(call.path, format!("/api/v1/library/{key}"));
    assert_eq!(call.query, "category=fiction%2Fsf");
    assert_eq!(call.authorization, format!("Bearer {TOKEN}"));
    assert_eq!(call.content_type, "application/epub+zip");
    assert_is_epub(&call.body);
    assert_eq!(calls[1].path, call.path, "the same book, the same place");
    assert_eq!(calls[1].authorization, "Bearer a-newer-token");
}

#[tokio::test]
async fn an_updated_book_goes_on_to_the_kindle_when_asked() {
    let kindle = json!({ "status": "queued", "device": "Kindle di Egon" });
    let folio = folio(200, taken("updated", kindle.clone())).await;
    let (_dir, _file, keys) = keys(&folio.url, TOKEN);
    let st = boot(&keys).await;
    let (status, body) = st
        .send(json!({ "target": "nord/diario.md", "kindle": true }))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "updated");
    assert_eq!(body["kindle"], kindle);
    // This document names no shelf.
    assert_eq!(folio.calls.lock().unwrap()[0].query, "kindle=1");
}

/// `[ebook] new_kindle_days` is for the books of what is new alone, the number
/// of a send for any book.
#[tokio::test]
async fn a_book_can_leave_the_kindle_by_itself() {
    let kindle = json!({ "status": "queued", "device": "Kindle di Egon", "keep_days": 14 });
    let folio = folio(200, taken("updated", kindle.clone())).await;
    let (_dir, _file, keys) = keys(&folio.url, TOKEN);
    let st = boot(&format!("new_kindle_days = 14\n{keys}")).await;
    let documents = FILES.iter().filter(|(rel, _)| rel.ends_with(".md")).count();
    st.new_ones("new=7d", documents).await;
    let head = json!({ "title": "Da leggere" });
    let list = st.list("libri", head, &[("viaggio.md", "")]).await;

    let diary = |mut body: Value| {
        body["target"] = json!("nord/diario.md");
        ("kb/libri/ebook/send", body)
    };
    let news = |mut body: Value| {
        body["new"] = json!("7d");
        ("ebook/send", body)
    };
    for ((route, body), query) in [
        (diary(json!({ "kindle": true })), "kindle=1"),
        (
            diary(json!({ "kindle": true, "kindle_days": 3 })),
            "kindle=1&keep_days=3",
        ),
        (diary(json!({ "kindle_days": 3 })), ""),
        (
            ("ebook/send", json!({ "list": [list], "kindle": true })),
            "kindle=1",
        ),
        (news(json!({ "kindle": true })), "kindle=1&keep_days=14"),
        (
            news(json!({ "kindle": true, "kindle_days": 3 })),
            "kindle=1&keep_days=3",
        ),
        (news(json!({})), ""),
    ] {
        let (status, answer) = st.ask("POST", route, body.clone()).await;
        assert_eq!(status, 200, "{body}: {answer}");
        assert_eq!(answer["kindle"], kindle, "what Folio says is passed on");
        assert_eq!(answer["notes"], json!([]), "{body}");
        let calls = folio.calls.lock().unwrap();
        assert_eq!(calls.last().unwrap().query, query, "{body}");
    }

    let calls = folio.calls.lock().unwrap().len();
    for days in [0, 366] {
        for (route, body) in [
            diary(json!({ "kindle": true, "kindle_days": days })),
            news(json!({ "kindle": true, "kindle_days": days })),
        ] {
            let (status, answer) = st.ask("POST", route, body).await;
            assert_eq!(status, 400, "{answer}");
            let detail = answer["detail"].as_str().unwrap();
            assert!(detail.contains("1 to 365"), "{detail}");
        }
    }
    // A daemon starts with a mistake in its settings; it is named as it is
    // written there, before the book goes out.
    let mut config = st.handles.config.write().await;
    config.ebook.as_mut().unwrap().new_kindle_days = Some(400);
    drop(config);
    let (route, body) = news(json!({ "kindle": true }));
    let (status, answer) = st.ask("POST", route, body).await;
    assert_eq!(status, 409, "{answer}");
    let detail = answer["detail"].as_str().unwrap();
    assert!(detail.contains("[ebook] new_kindle_days"), "{detail}");
    assert_eq!(folio.calls.lock().unwrap().len(), calls);
}

#[tokio::test]
async fn a_folio_that_does_not_know_the_days_is_named_in_the_answer() {
    for (kindle, said) in [
        (
            json!({ "status": "queued", "device": "Kindle di Egon" }),
            true,
        ),
        (
            json!({ "status": "already", "device": "Kindle di Egon" }),
            true,
        ),
        // There is no copy that could stay.
        (json!({ "status": "none", "device": null }), false),
    ] {
        let folio = folio(200, taken("updated", kindle.clone())).await;
        let (_dir, _file, keys) = keys(&folio.url, TOKEN);
        let st = boot(&keys).await;
        let ask = json!({ "target": "faro", "kindle": true, "kindle_days": 14 });
        let (status, answer) = st.send(ask).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["kindle"], kindle);
        let notes = answer["notes"].to_string();
        assert_eq!(notes.contains("stays on the Kindle"), said, "{notes}");
        let (_, answer) = st.send(json!({ "target": "faro", "kindle": true })).await;
        assert_eq!(answer["notes"], json!([]), "nobody asked for days");
    }
}

#[tokio::test]
async fn a_refusal_of_folio_is_a_502_with_its_reason_and_without_the_token() {
    for (status, answer, reason) in [
        (401, r#"{"error":"bad token"}"#, "bad token"),
        (422, r#"{"error":"unknown category"}"#, "unknown category"),
        // A sign-in page, and a page that is not Folio's import at all.
        (302, "", "302"),
        (200, "<!doctype html><title>Welcome</title>", "200"),
        (500, "it broke", "500"),
    ] {
        let folio = folio(status, answer.to_string()).await;
        let (_dir, _file, keys) = keys(&folio.url, TOKEN);
        let st = boot(&keys).await;
        let (got, body) = st.send(json!({ "target": "viaggio.md" })).await;
        assert_eq!(got, 502, "{status}: {body}");
        assert_eq!(body["type"], "urn:kb:errors:folio");
        let detail = body["detail"].as_str().unwrap();
        assert!(detail.contains(reason), "{status}: {detail}");
        assert!(!body.to_string().contains(TOKEN), "{body}");
        let calls = folio.calls.lock().unwrap().len();
        assert_eq!(calls, 1, "{status}: a redirect is not followed");
    }
}

#[tokio::test]
async fn an_unreachable_folio_is_a_502() {
    let nobody = format!("http://127.0.0.1:{}", common::free_port());
    let (_dir, _file, keys) = keys(&nobody, TOKEN);
    let st = boot(&keys).await;
    let (status, body) = st.send(json!({ "target": "viaggio.md" })).await;
    assert_eq!(status, 502, "{body}");
    let detail = body["detail"].as_str().unwrap();
    assert!(detail.contains("cannot be reached"), "{detail}");
    assert!(!detail.contains(TOKEN), "{detail}");
}

#[tokio::test]
async fn a_send_without_a_folio_or_a_token_is_a_409_that_names_the_key() {
    let st = boot("").await;
    let (status, body) = st.send(json!({ "target": "viaggio.md" })).await;
    assert_eq!(status, 409, "{body}");
    assert!(body["detail"].as_str().unwrap().contains("folio_url"));
    // A target that is not there is said first.
    assert_eq!(st.send(json!({ "target": "niente" })).await.0, 404);

    let folio = folio(201, taken("created", Value::Null)).await;
    let (_dir, token_file, keys) = keys(&folio.url, "");
    let st = boot(&keys).await;
    // Empty, then not a token, then missing.
    for content in [Some("\n"), Some("two\u{7}bells"), None] {
        match content {
            Some(text) => std::fs::write(&token_file, text).unwrap(),
            None => std::fs::remove_file(&token_file).unwrap(),
        }
        let (status, body) = st.send(json!({ "target": "viaggio.md" })).await;
        assert_eq!(status, 409, "{content:?}: {body}");
        let detail = body["detail"].as_str().unwrap();
        assert!(detail.contains("folio_token_file"), "{detail}");
        assert!(!detail.contains("bells"), "{detail}");
    }
    assert!(folio.calls.lock().unwrap().is_empty());
}

// ------------------------------------------------------- the books that were sent

/// A Folio with a memory: it takes books, says which it has, and can be made
/// to answer everything, or only the books, with an error.
#[derive(Clone, Default)]
struct Library {
    has: Arc<Mutex<BTreeMap<String, String>>>,
    taken: Arc<Mutex<Vec<Sent>>>,
    asked: Arc<Mutex<usize>>,
    away: Arc<Mutex<Option<u16>>>,
    refuses: Arc<Mutex<Option<u16>>>,
    /// While it is there, a book that arrives waits for one of its permits.
    gate: Arc<Mutex<Option<Arc<Semaphore>>>>,
    arrived: Arc<Mutex<usize>>,
}

#[derive(Clone)]
struct Sent {
    key: String,
    kindle: bool,
    text: String,
}

impl Library {
    /// The address to put into `[ebook] folio_url`.
    async fn open(&self) -> String {
        let library = self.clone();
        let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
            let library = library.clone();
            async move {
                let (parts, body) = req.into_parts();
                let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
                let gate = library.gate.lock().unwrap().clone();
                if let (Some(gate), true) = (gate, parts.method == "PUT") {
                    *library.arrived.lock().unwrap() += 1;
                    drop(gate.acquire().await);
                }
                let (status, answer) = library.answer(&parts, &body);
                axum::http::Response::builder()
                    .status(status)
                    .body(axum::body::Body::from(answer.to_string()))
                    .unwrap()
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }

    fn answer(&self, parts: &axum::http::request::Parts, body: &[u8]) -> (u16, Value) {
        *self.asked.lock().unwrap() += 1;
        if let Some(status) = *self.away.lock().unwrap() {
            return (status, json!({ "error": "closed for the night" }));
        }
        let mut has = self.has.lock().unwrap();
        if parts.method == "GET" && parts.uri.path() == "/api/v1/library" {
            let book = |(key, title): (&String, &String)| {
                json!({
                    "key": key, "title": title, "url": SHELF,
                    "notes": { "count": 0, "rev": "0000000000000000" },
                })
            };
            return (
                200,
                json!({ "books": has.iter().map(book).collect::<Vec<_>>() }),
            );
        }
        if let Some(status) = *self.refuses.lock().unwrap() {
            return (status, json!({ "error": "no room on the shelf" }));
        }
        let key = parts.uri.path().rsplit('/').next().unwrap().to_string();
        let query = parts.uri.query().unwrap_or_default();
        self.taken.lock().unwrap().push(Sent {
            key: key.clone(),
            kindle: query.contains("kindle=1"),
            text: text_of(body),
        });
        let before = has.insert(key, "Il faro spento".into());
        let status = if before.is_some() {
            "updated"
        } else {
            "created"
        };
        let answer = json!({
            "status": status,
            "book": { "public_id": "abc", "title": "Il faro spento", "url": SHELF },
            "kindle": null,
        });
        (200, answer)
    }

    /// From now on books wait at the door.
    fn hold(&self) -> Arc<Semaphore> {
        let gate = Arc::new(Semaphore::new(0));
        *self.gate.lock().unwrap() = Some(gate.clone());
        gate
    }

    /// The first of them stands there.
    async fn at_the_door(&self) {
        common::poll_until("a book at the door", || async {
            let arrived = *self.arrived.lock().unwrap();
            (arrived > 0).then_some(())
        })
        .await
    }

    fn sends(&self) -> usize {
        self.taken.lock().unwrap().len()
    }

    fn last(&self) -> Sent {
        self.taken.lock().unwrap().last().unwrap().clone()
    }

    fn asked(&self) -> usize {
        *self.asked.lock().unwrap()
    }
}

/// The task, looked at by the minute.
struct Clock {
    keeper: Keeper,
    start: Instant,
}

impl Clock {
    fn new() -> Self {
        Self {
            keeper: Keeper::new(Rhythm::default()),
            start: Instant::now(),
        }
    }

    async fn at(&mut self, st: &Stack, minute: u64) {
        let now = self.start + Duration::from_secs(minute * 60);
        self.keeper.tick(&st.handles, now).await;
    }
}

/// A daemon with a kept book of `faro`, sent once.
async fn keeping() -> (Stack, Library, tempfile::TempDir) {
    let library = Library::default();
    let (dir, _file, keys) = keys(&library.open().await, TOKEN);
    let st = boot(&keys).await;
    let body = json!({ "target": "faro", "keep": true, "kindle": true });
    let (status, body) = st.send(body).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["keep"], true);
    (st, library, dir)
}

const EDITED: &str = "# Il ritorno\n\nEgon riaccese il faro con le sue mani.\n";

#[tokio::test]
async fn a_sent_book_is_on_the_list_until_kb_forgets_it() {
    let (st, library, _dir) = keeping().await;
    let book = st.kept().await;
    assert_eq!(book["title"], "Il faro spento");
    assert_eq!(book["url"], SHELF);
    assert_eq!(book["kb"], "libri");
    assert_eq!(book["source_label"], "faro/");
    assert_eq!(book["keep"], true);
    assert_eq!(book["problem"], Value::Null);
    let preview: Value = st.get("ebook/plan", "faro").await.json().await.unwrap();
    assert_eq!(preview["keep"], true);
    assert_eq!(preview["sent"], book["last_sent"]);
    let other: Value = st.get("ebook/plan", "viaggio").await.json().await.unwrap();
    assert_eq!(
        (&other["keep"], &other["sent"]),
        (&json!(false), &Value::Null)
    );

    // A send that says nothing about it leaves it kept.
    let (_, body) = st.send(json!({ "target": "faro" })).await;
    assert_eq!(body["keep"], true);
    let route = format!("ebooks/{}", book["key"].as_str().unwrap());
    let (status, body) = st.ask("PATCH", &route, json!({ "keep": false })).await;
    assert_eq!((status, &body["keep"]), (200, &json!(false)), "{body}");
    assert_eq!(st.kept().await["keep"], false);

    let sends = library.sends();
    assert_eq!(st.ask("DELETE", &route, Value::Null).await.0, 204);
    let (_, all) = st.ask("GET", "ebooks", Value::Null).await;
    assert_eq!(all["books"], json!([]));
    assert_eq!(
        (&all["folio"], &all["notes"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(st.ask("DELETE", &route, Value::Null).await.0, 404);
    assert_eq!(
        st.ask("PATCH", &route, json!({ "keep": true })).await.0,
        404
    );
    assert_eq!(library.sends(), sends, "Folio keeps the book");
}

#[tokio::test]
async fn a_kept_book_is_sent_again_once_its_text_was_left_alone() {
    let (st, library, _dir) = keeping().await;
    let mut events = st.handles.bus.subscribe();
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 60).await;
    assert_eq!(library.asked(), 1, "nothing changed, so nobody is asked");

    st.write("faro/02-ritorno.md", "# Il ritorno\n\nMezza frase\n");
    clock.at(&st, 61).await;
    st.write("faro/02-ritorno.md", EDITED);
    clock.at(&st, 70).await;
    clock.at(&st, 84).await;
    assert_eq!(library.sends(), 1, "he was writing 14 minutes ago");
    clock.at(&st, 85).await;
    assert_eq!(library.sends(), 2);
    let sent = library.last();
    assert!(sent.text.contains("riaccese il faro"), "{}", sent.text);
    assert!(!sent.kindle, "one taken off the Kindle stays off");
    assert_eq!(sent.key, st.kept().await["key"]);
    let event = loop {
        let envelope = events.recv().await.unwrap();
        if envelope.payload.get("by_itself").is_some() {
            break envelope.payload;
        }
    };
    assert_eq!(event["by_itself"], true);
    assert_eq!(event["status"], "updated");
    clock.at(&st, 86).await;
    clock.at(&st, 200).await;
    assert_eq!(library.sends(), 2, "once");
}

#[tokio::test]
async fn a_send_goes_on_when_the_caller_hangs_up() {
    let library = Library::default();
    let (_dir, _file, keys) = keys(&library.open().await, TOKEN);
    let st = boot(&keys).await;
    let gate = library.hold();
    let request = st
        .client
        .post(format!("http://{}/api/kb/libri/ebook/send", st.addr))
        .header("X-Requested-By", "kb-cli")
        .json(&json!({ "target": "faro", "keep": true }));
    let caller = tokio::spawn(request.send());
    library.at_the_door().await;
    caller.abort();
    assert!(caller.await.is_err());
    // Time for the daemon to see that nobody is there any more.
    tokio::time::sleep(Duration::from_millis(300)).await;
    gate.add_permits(1);
    common::poll_until("the book is on the list, and kept", || async {
        let (_, all) = st.ask("GET", "ebooks", Value::Null).await;
        (all["books"][0]["keep"] == true).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_copy_sent_by_hand_meanwhile_is_not_replaced() {
    let (st, library, _dir) = keeping().await;
    st.write("faro/02-ritorno.md", EDITED);
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    let gate = library.hold();
    let by_hand = st.send(json!({ "target": "faro" }));
    let by_itself = async {
        library.at_the_door().await;
        // The task sees the old copy in the ledger, and makes the book too.
        let release = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            gate.add_permits(1);
        };
        tokio::join!(clock.at(&st, 15), release);
    };
    let ((status, body), ()) = tokio::join!(by_hand, by_itself);
    assert_eq!(status, 200, "{body}");
    assert_eq!(library.sends(), 2, "the first one and the one by hand");
    clock.at(&st, 16).await;
    clock.at(&st, 40).await;
    assert_eq!(library.sends(), 2);
}

#[tokio::test]
async fn a_book_forgotten_while_it_is_sent_stays_forgotten() {
    let (st, library, _dir) = keeping().await;
    let route = format!("ebooks/{}", st.kept().await["key"].as_str().unwrap());
    st.write("faro/02-ritorno.md", EDITED);
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    let gate = library.hold();
    let forget = async {
        library.at_the_door().await;
        let (status, _) = st.ask("DELETE", &route, Value::Null).await;
        gate.add_permits(1);
        status
    };
    let ((), status) = tokio::join!(clock.at(&st, 15), forget);
    assert_eq!(status, 204);
    assert_eq!(library.sends(), 2, "it was on its way already");
    let (_, all) = st.ask("GET", "ebooks", Value::Null).await;
    assert_eq!(all["books"], json!([]));
}

const PAGE_WITH_PICTURE: &str =
    "# Il ritorno\n\nEgon vide la luce.\n\n![La luce del faro](luce.svg)\n";

fn light(radius: u32) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 100 100\" width=\"100\" \
         height=\"100\"><circle cx=\"50\" cy=\"50\" r=\"{radius}\" fill=\"black\"/></svg>"
    )
}

#[tokio::test]
async fn a_new_picture_alone_is_a_change_and_one_away_for_a_moment_is_not() {
    let library = Library::default();
    let (_dir, _file, keys) = keys(&library.open().await, TOKEN);
    let st = boot(&keys).await;
    st.write("faro/02-ritorno.md", PAGE_WITH_PICTURE);
    st.write("faro/luce.svg", &light(10));
    let (status, body) = st.send(json!({ "target": "faro", "keep": true })).await;
    assert_eq!(status, 200, "{body}");

    st.write("faro/luce.svg", &light(45));
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 14).await;
    assert_eq!(library.sends(), 1, "it was drawn 14 minutes ago");
    clock.at(&st, 15).await;
    assert_eq!(library.sends(), 2);

    let picture = st.tmp.path().join("corpus/faro/luce.svg");
    let away = st.tmp.path().join("luce-altrove.svg");
    std::fs::rename(&picture, &away).unwrap();
    clock.at(&st, 20).await;
    clock.at(&st, 34).await;
    std::fs::rename(&away, &picture).unwrap();
    clock.at(&st, 35).await;
    clock.at(&st, 50).await;
    clock.at(&st, 70).await;
    assert_eq!(library.sends(), 2);
}

/// From a camera whose clock is wrong.
#[tokio::test]
async fn a_picture_dated_tomorrow_does_not_make_the_book_again_and_again() {
    let library = Library::default();
    let (_dir, _file, keys) = keys(&library.open().await, TOKEN);
    let st = boot(&keys).await;
    st.write("faro/02-ritorno.md", PAGE_WITH_PICTURE);
    st.write("faro/luce.svg", &light(10));
    let picture = st.tmp.path().join("corpus/faro/luce.svg");
    let picture = std::fs::File::options().write(true).open(picture).unwrap();
    picture
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(24 * 60 * 60))
        .unwrap();
    let (status, body) = st.send(json!({ "target": "faro", "keep": true })).await;
    assert_eq!(status, 200, "{body}");
    let mut clock = Clock::new();
    for minute in [0, 15, 30, 45] {
        clock.at(&st, minute).await;
    }
    assert_eq!(library.asked(), 1, "only the send by hand");
}

#[tokio::test]
async fn a_new_chapter_in_the_folder_is_a_change_too() {
    let (st, library, _dir) = keeping().await;
    st.write(
        "faro/03-coda.md",
        "# La coda\n\nSerena spense la lampada.\n",
    );
    common::poll_until("the new chapter", || async {
        (st.chapters("faro").await.len() == 3).then_some(())
    })
    .await;
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 15).await;
    assert_eq!(library.sends(), 2);
    assert!(library.last().text.contains("spense la lampada"));
}

#[tokio::test]
async fn a_touched_file_with_the_same_text_is_not_sent() {
    let (st, library, _dir) = keeping().await;
    let file = st.tmp.path().join("corpus/faro/01-partenza.md");
    let file = std::fs::File::options().write(true).open(file).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_secs(5))
        .unwrap();
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 15).await;
    assert_eq!(library.sends(), 1);
    // It is remembered: the same files are not read again.
    let asked = library.asked();
    clock.at(&st, 60).await;
    clock.at(&st, 120).await;
    assert_eq!(library.asked(), asked);
}

#[tokio::test]
async fn a_book_deleted_in_folio_is_not_made_again() {
    let (st, library, _dir) = keeping().await;
    library.has.lock().unwrap().clear();
    st.write("faro/02-ritorno.md", EDITED);
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 15).await;
    assert_eq!(library.sends(), 1);
    let book = st.kept().await;
    assert_eq!(book["keep"], false);
    assert_eq!(book["problem"]["person"], true);
    let why = book["problem"]["text"].as_str().unwrap();
    assert!(why.contains("deleted in Folio"), "{why}");
    // By hand it comes back, and all is well.
    let (status, _) = st.send(json!({ "target": "faro", "keep": true })).await;
    assert_eq!(status, 200);
    let book = st.kept().await;
    assert_eq!(
        (&book["keep"], &book["problem"]),
        (&json!(true), &Value::Null)
    );
}

#[tokio::test]
async fn a_folio_that_is_away_is_asked_again_ever_less_often() {
    let (st, library, _dir) = keeping().await;
    *library.away.lock().unwrap() = Some(503);
    st.write("faro/02-ritorno.md", EDITED);
    let mut clock = Clock::new();
    let before = library.asked();
    clock.at(&st, 0).await;
    let mut tries = Vec::new();
    for minute in 15..32 {
        let asked = library.asked();
        clock.at(&st, minute).await;
        if library.asked() > asked {
            tries.push(minute);
        }
    }
    assert_eq!(tries, [15, 17, 21, 29]);
    assert_eq!(library.asked(), before + tries.len());
    let problem = st.kept().await["problem"].clone();
    assert_eq!(problem["person"], false, "{problem}");
    assert_eq!(st.kept().await["keep"], true);

    *library.away.lock().unwrap() = None;
    clock.at(&st, 45).await;
    assert_eq!(library.sends(), 2);
    assert_eq!(st.kept().await["problem"], Value::Null);
}

#[tokio::test]
async fn a_refusal_of_folio_waits_for_a_person_or_for_another_text() {
    let (st, library, dir) = keeping().await;
    *library.refuses.lock().unwrap() = Some(422);
    st.write("faro/02-ritorno.md", EDITED);
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 15).await;
    let problem = st.kept().await["problem"].clone();
    assert_eq!(problem["person"], true);
    let why = problem["text"].as_str().unwrap();
    assert!(why.contains("no room on the shelf"), "{why}");
    let asked = library.asked();
    clock.at(&st, 600).await;
    assert_eq!(library.asked(), asked, "the same would be refused again");

    // A new token is something a person did.
    std::fs::write(dir.path().join("folio-token"), "a-newer-token\n").unwrap();
    clock.at(&st, 601).await;
    assert!(library.asked() > asked);

    *library.refuses.lock().unwrap() = None;
    st.write(
        "faro/02-ritorno.md",
        "# Il ritorno\n\nUn altro finale, breve.\n",
    );
    clock.at(&st, 610).await;
    clock.at(&st, 625).await;
    assert_eq!(library.sends(), 2);
    assert_eq!(st.kept().await["problem"], Value::Null);
}

/// The reason was in Folio, where kb cannot see that it is gone.
#[tokio::test]
async fn ticking_a_refused_book_again_tries_it_again() {
    let (st, library, _dir) = keeping().await;
    let route = format!("ebooks/{}", st.kept().await["key"].as_str().unwrap());
    *library.refuses.lock().unwrap() = Some(409);
    st.write("faro/02-ritorno.md", EDITED);
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 15).await;
    assert_eq!(st.kept().await["problem"]["person"], true);
    *library.refuses.lock().unwrap() = None;
    clock.at(&st, 16).await;
    assert_eq!(library.sends(), 1);
    let (status, body) = st.ask("PATCH", &route, json!({ "keep": true })).await;
    assert_eq!(status, 200, "{body}");
    clock.at(&st, 17).await;
    assert_eq!(library.sends(), 2);
    assert_eq!(st.kept().await["problem"], Value::Null);
}

/// Unticked while Folio had the book in its hands: nobody hears of the refusal,
/// so it must not count either.
#[tokio::test]
async fn a_refusal_that_nobody_could_read_is_not_remembered() {
    let (st, library, _dir) = keeping().await;
    let route = format!("ebooks/{}", st.kept().await["key"].as_str().unwrap());
    *library.refuses.lock().unwrap() = Some(409);
    st.write("faro/02-ritorno.md", EDITED);
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    let gate = library.hold();
    let untick = async {
        library.at_the_door().await;
        let (status, _) = st.ask("PATCH", &route, json!({ "keep": false })).await;
        gate.add_permits(1);
        status
    };
    let ((), status) = tokio::join!(clock.at(&st, 15), untick);
    assert_eq!(status, 200);
    *library.refuses.lock().unwrap() = None;
    st.ask("PATCH", &route, json!({ "keep": true })).await;
    assert_eq!(st.kept().await["problem"], Value::Null);
    clock.at(&st, 16).await;
    clock.at(&st, 31).await;
    assert_eq!(library.sends(), 2);
}

#[tokio::test]
async fn a_new_id_makes_another_book_that_is_kept_in_place_of_the_old_one() {
    let (st, library, _dir) = keeping().await;
    let old = st.kept().await["key"].clone();
    let file = st.tmp.path().join("corpus/faro/ebook.toml");
    let manifest = std::fs::read_to_string(file).unwrap();
    st.write(
        "faro/ebook.toml",
        &format!("{manifest}id = \"altro-faro\"\n"),
    );
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 15).await;
    assert_eq!(library.sends(), 1, "no second copy by itself");
    let problem = st.kept().await["problem"].clone();
    let why = problem["text"].as_str().unwrap();
    assert!(why.contains("by hand") && why.contains("untick"), "{why}");

    let (status, body) = st.send(json!({ "target": "faro" })).await;
    assert_eq!((status, &body["keep"]), (200, &json!(true)), "{body}");
    let (_, all) = st.ask("GET", "ebooks", Value::Null).await;
    let books = all["books"].as_array().unwrap();
    assert_eq!(books.len(), 2);
    for book in books {
        assert_eq!(book["problem"], Value::Null, "{book}");
        assert_eq!(book["keep"], json!(book["key"] != old), "{book}");
    }
}

#[tokio::test]
async fn a_broken_manifest_is_said_and_mending_it_is_enough() {
    let (st, library, _dir) = keeping().await;
    let good = std::fs::read_to_string(st.tmp.path().join("corpus/faro/ebook.toml")).unwrap();
    st.write("faro/ebook.toml", "titolo = \"Il faro\"\n");
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    assert_eq!(st.kept().await["problem"], Value::Null, "he may be at it");
    clock.at(&st, 15).await;
    let problem = st.kept().await["problem"].clone();
    assert_eq!(problem["person"], true);
    assert!(problem["text"].as_str().unwrap().contains("titolo"));

    st.write("faro/ebook.toml", &good.replace("spento", "acceso"));
    clock.at(&st, 20).await;
    clock.at(&st, 35).await;
    assert_eq!(library.sends(), 2);
    assert!(library.last().text.contains("Il faro acceso"));
    assert_eq!(st.kept().await["problem"], Value::Null);
}

#[tokio::test]
async fn nothing_is_sent_while_the_source_is_paused() {
    let (st, library, _dir) = keeping().await;
    let gate = st.handles.kbs.values().next().unwrap().ingest.gate();
    gate.set_paused(true);
    st.write("faro/02-ritorno.md", EDITED);
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 60).await;
    assert_eq!(library.sends(), 1);
    assert_eq!(st.kept().await["problem"], Value::Null);
    // Somebody may have forgotten it.
    let day = 24 * 60;
    clock.at(&st, day + 1).await;
    let problem = st.kept().await["problem"].clone();
    assert_eq!(problem["person"], true, "{problem}");
    let why = problem["text"].as_str().unwrap();
    assert!(why.contains("libri is paused"), "{why}");

    gate.set_paused(false);
    clock.at(&st, day + 2).await;
    clock.at(&st, day + 17).await;
    assert_eq!(library.sends(), 2);
    assert_eq!(st.kept().await["problem"], Value::Null);
}

// ----------------------------------------------------------------- reading lists

const WORK: &[(&str, &str)] = &[
    ("piano.md", "# Il piano\n\nPrima le case, poi il ponte.\n"),
    ("viaggio.md", "# Trasferta\n\nDue giorni con Elmer.\n"),
];

#[tokio::test]
async fn lists_of_two_kbs_are_one_book_in_their_order() {
    let library = Library::default();
    let (_dir, _file, keys) = keys(&library.open().await, TOKEN);
    let st = boot_beside(&keys, WORK).await;
    let head = json!({ "title": "Da leggere", "description": "Per il treno." });
    let mine = [
        ("viaggio.md", ""),
        ("sud/diario.md", ""),
        ("nord/diario.md", ""),
    ];
    let first = st.list("libri", head, &mine).await;
    let head = json!({ "title": "Da Leggere" });
    let second = st
        .list(
            "lavoro",
            head,
            &[("viaggio.md", ""), ("piano.md", "Prima questo.")],
        )
        .await;

    let route = format!("ebook/plan?list={first}");
    let (_, alone) = st.ask("GET", &route, Value::Null).await;
    assert_eq!(
        table(&alone),
        [
            row("", "libri", "viaggio.md"),
            row("", "libri", "sud/diario.md"),
            row("", "libri", "nord/diario.md"),
        ],
        "the order of the list, and no part for one kb"
    );
    assert_eq!(alone["plan"]["title"], "Da leggere");
    assert_eq!(alone["plan"]["description"], "Per il treno.");

    let route = format!("ebook/plan?list={first}&list={second}");
    let (_, both) = st.ask("GET", &route, Value::Null).await;
    assert_eq!(
        table(&both),
        [
            row("libri", "libri", "viaggio.md"),
            row("libri", "libri", "sud/diario.md"),
            row("libri", "libri", "nord/diario.md"),
            row("lavoro", "lavoro", "viaggio.md"),
            row("lavoro", "lavoro", "piano.md"),
        ]
    );
    let resp = reqwest::get(format!(
        "http://{}/api/ebook?list={first}&list={second}",
        st.addr
    ));
    let text = text_of(&resp.await.unwrap().bytes().await.unwrap());
    for words in ["Prima questo.", "Due giorni con Elmer", "Una pagina sola"] {
        assert!(text.contains(words), "{words}: {text}");
    }

    // Kept: another order in the list, and nothing else, is another book.
    let body = json!({ "list": [first], "keep": true });
    let (status, sent) = st.ask("POST", "ebook/send", body).await;
    assert_eq!(status, 200, "{sent}");
    let (_, again) = st
        .ask("GET", &format!("ebook/plan?list={first}"), Value::Null)
        .await;
    assert_eq!(again["keep"], true);
    assert_eq!(st.kept().await["source_label"], "Reading list");
    let (_, list) = st
        .ask(
            "GET",
            &format!("kb/libri/lists/{}", &first[6..]),
            Value::Null,
        )
        .await;
    let entries = list["entries"].as_array().unwrap();
    let last = entries.last().unwrap()["id"].as_str().unwrap();
    let route = format!("kb/libri/lists/{}/entries/{last}", &first[6..]);
    let (status, moved) = st.ask("PATCH", &route, json!({ "position": 0 })).await;
    assert_eq!(status, 200, "{moved}");
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 15).await;
    assert_eq!(library.sends(), 2);
    let text = library.last().text;
    assert!(text.find("Neve.").unwrap() < text.find("Una pagina sola").unwrap());
}

/// The other kb does not know what this one must not let out.
#[tokio::test]
async fn the_words_of_a_list_are_under_the_rules_of_its_own_kb() {
    let st = boot_beside("", WORK).await;
    let head = json!({ "title": "Per Acme", "description": "Appunti per la Acme." });
    let first = st.list("libri", head, &[("viaggio.md", "")]).await;
    let head = json!({ "title": "Per Acme" });
    let second = st.list("lavoro", head, &[("piano.md", "")]).await;
    let route = format!("ebook/plan?list={first}&list={second}");
    let (_, both) = st.ask("GET", &route, Value::Null).await;
    assert_eq!(both["plan"]["title"], "Per un cliente");
    assert_eq!(both["plan"]["description"], "Appunti per la un cliente.");

    // Once it gives nothing to the book, it does not speak for it.
    std::fs::remove_file(st.tmp.path().join("corpus/viaggio.md")).unwrap();
    let alone = common::poll_until("only the other list", || async {
        let (_, body) = st.ask("GET", &route, Value::Null).await;
        (table(&body) == [row("", "lavoro", "piano.md")]).then_some(body)
    })
    .await;
    assert_eq!(alone["plan"]["title"], "Per Acme", "its own kb has no rule");
    assert_eq!(alone["plan"]["description"], Value::Null);
}

#[tokio::test]
async fn an_entry_whose_document_is_gone_is_named_and_left_out() {
    let st = boot("").await;
    let head = json!({ "title": "Da leggere" });
    let entries = [("viaggio.md", ""), ("nord/diario.md", "")];
    let list = st.list("libri", head, &entries).await;
    std::fs::remove_file(st.tmp.path().join("corpus/viaggio.md")).unwrap();
    let route = format!("ebook/plan?list={list}");
    let left = common::poll_until("the entry is left out", || async {
        let (_, body) = st.ask("GET", &route, Value::Null).await;
        let notes = body["plan"]["notes"].as_array()?.clone();
        let named = |note: &Value| note.as_str().unwrap().contains("no longer in libri");
        notes.iter().any(named).then_some(body)
    })
    .await;
    assert_eq!(table(&left), [row("", "libri", "nord/diario.md")]);
    let notes = left["plan"]["notes"].to_string();
    assert!(notes.contains("entry 1"), "{notes}");
}

#[tokio::test]
async fn two_passages_of_one_document_are_one_chapter_with_both_notes() {
    let st = boot("").await;
    let list = st.list("libri", json!({ "title": "Brani" }), &[]).await;
    let route = format!("kb/libri/lists/{}/entries", &list[6..]);
    for (snippet, note) in [("Una pagina", "Bello."), ("sola", "Vero?")] {
        let anchor = json!({
            "kind": "selection", "css_path": "p", "offset": 0, "snippet": snippet,
        });
        let entry = json!({ "path": "viaggio.md", "anchor": anchor, "note": note });
        let (status, answer) = st.ask("POST", &route, entry).await;
        assert_eq!(status, 201, "{answer}");
    }
    let (_, body) = st
        .ask("GET", &format!("ebook/plan?list={list}"), Value::Null)
        .await;
    assert_eq!(table(&body), [row("", "libri", "viaggio.md")]);
    assert!(body["plan"]["notes"].to_string().contains("whole document"));
    let resp = reqwest::get(format!("http://{}/api/ebook?list={list}", st.addr));
    let text = text_of(&resp.await.unwrap().bytes().await.unwrap());
    assert!(text.contains("Bello.") && text.contains("Vero?"), "{text}");
}

#[tokio::test]
async fn a_list_that_cannot_be_a_book_is_refused_with_the_reason() {
    let st = boot("").await;
    let empty = st.list("libri", json!({ "title": "Vuota" }), &[]).await;
    for (query, status, why) in [
        (format!("list={empty}"), 400, "Vuota"),
        ("list=libri/l_000000000000".into(), 404, "l_000000000000"),
        ("list=altra/l_1".into(), 404, "altra"),
        ("list=senza-barra".into(), 400, "senza-barra"),
        (format!("list={empty}&new=7d"), 400, "not both"),
        (String::new(), 400, "list=<kb>/<id>"),
        ("new=ieri".into(), 400, "ieri"),
        ("new=0d".into(), 400, "7d"),
        ("new=7d&kb=altra".into(), 404, "altra"),
    ] {
        let (got, body) = st
            .ask("GET", &format!("ebook/plan?{query}"), Value::Null)
            .await;
        assert_eq!(got, status, "{query}: {body}");
        let detail = body["detail"].as_str().unwrap();
        assert!(detail.contains(why), "{query}: {detail}");
    }
}

// ------------------------------------------------------------------- what is new

impl Stack {
    /// As if kb had seen the document first `days` ago.
    fn seen_days_ago(&self, kb: &str, rel: &str, days: i64) {
        let kb = kb_core::types::KbName::new(kb).unwrap();
        let db = rusqlite::Connection::open(self.handles.paths.kb_sqlite(&kb)).unwrap();
        db.busy_timeout(Duration::from_secs(10)).unwrap();
        let then = chrono::Utc::now().timestamp() - days * 24 * 60 * 60;
        let id = ArtifactId::from_path(rel).as_str().to_string();
        let changed = db
            .execute(
                "UPDATE doc_first_seen SET first_indexed_unix = ?1 WHERE artifact_id = ?2",
                rusqlite::params![then, id],
            )
            .unwrap();
        assert_eq!(changed, 1, "{rel} was seen");
    }

    /// The plan of what is new, once it has `chapters` of them: a document is
    /// listed a moment before kb writes down when it saw it.
    async fn new_ones(&self, query: &str, chapters: usize) -> Value {
        let route = format!("ebook/plan?{query}");
        common::poll_until(query, || async {
            let (_, body) = self.ask("GET", &route, Value::Null).await;
            let found = body["plan"]["chapters"].as_array()?.len();
            (found == chapters).then_some(body)
        })
        .await
    }
}

#[tokio::test]
async fn what_is_new_is_what_kb_saw_first_in_these_days() {
    let documents = FILES.iter().filter(|(rel, _)| rel.ends_with(".md")).count();
    let beside = [
        WORK[0],
        WORK[1],
        (
            "promemoria.md",
            "---\nkb-category: note\n---\n# Promemoria\n\nChiamare Egon.\n",
        ),
        (
            "ricordo.md",
            "---\nkb-category: memory-fact\n---\n# Ricordo\n\nIl faro.\n",
        ),
    ];
    let library = Library::default();
    let (_dir, _file, keys) = keys(&library.open().await, TOKEN);
    let st = boot_beside(&format!("language = \"it\"\n{keys}"), &beside).await;
    st.new_ones("new=7d", documents + 2).await;
    for (rel, _) in FILES.iter().filter(|(rel, _)| rel.ends_with(".md")) {
        st.seen_days_ago("libri", rel, 30);
    }
    st.seen_days_ago("libri", "nord/diario.md", 2);
    st.seen_days_ago("libri", "viaggio.md", 4);
    st.seen_days_ago("lavoro", "piano.md", 6);

    let (_, body) = st.ask("GET", "ebook/plan?new=7d", Value::Null).await;
    assert_eq!(
        table(&body),
        [
            row("lavoro", "lavoro", "piano.md"),
            row("lavoro", "lavoro", "viaggio.md"),
            row("libri", "libri", "viaggio.md"),
            row("libri", "libri", "nord/diario.md"),
        ],
        "a part for each kb, the oldest first, no note and no memory"
    );
    assert_eq!(body["plan"]["series"], "Novità");
    let title = body["plan"]["title"].as_str().unwrap();
    assert!(title.starts_with("Novità, "), "{title}");
    let (_, one) = st
        .ask("GET", "ebook/plan?new=3d&kb=libri", Value::Null)
        .await;
    assert_eq!(table(&one), [row("", "libri", "nord/diario.md")]);

    // The same days again are the same book.
    for _ in 0..2 {
        let (status, sent) = st.ask("POST", "ebook/send", json!({ "new": "7d" })).await;
        assert_eq!(status, 200, "{sent}");
    }
    let taken = library.taken.lock().unwrap().clone();
    assert_eq!(taken[0].key, taken[1].key);

    let (status, body) = st
        .ask("GET", "ebook/plan?new=1d&kb=libri", Value::Null)
        .await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["type"], "urn:kb:errors:nothing-new");
    let body = json!({ "new": "1d", "kb": "libri" });
    assert_eq!(st.ask("POST", "ebook/send", body).await.0, 404);
    assert_eq!(library.sends(), 2, "nothing new, nothing sent");
}

#[tokio::test]
async fn too_much_that_is_new_is_counted_and_the_newest_stay() {
    let many: Vec<(String, String)> = (1..=43)
        .map(|n| {
            (
                format!("n{n:02}.md"),
                format!("# Pezzo {n}\n\nTesto {n}.\n"),
            )
        })
        .collect();
    let many: Vec<(&str, &str)> = many.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let st = boot_beside("", &many).await;
    st.new_ones("new=7d&kb=lavoro", 40).await;
    let old = ["n10.md", "n20.md", "n30.md"];
    common::poll_until("all of them are new", || async {
        let (_, body) = st
            .ask("GET", "ebook/plan?new=7d&kb=lavoro", Value::Null)
            .await;
        let notes = body["plan"]["notes"].to_string();
        notes.contains("3 more documents").then_some(())
    })
    .await;
    for rel in old {
        st.seen_days_ago("lavoro", rel, 3);
    }
    let body = st.new_ones("new=7d&kb=lavoro", 40).await;
    let paths: Vec<String> = table(&body).into_iter().map(|row| row.2).collect();
    assert!(old.iter().all(|rel| !paths.contains(&rel.to_string())));

    // What the settings leave out takes no place of another one.
    st.choose(&["lavoro/n4[1-3].md"], &[]).await;
    let (_, body) = st
        .ask("GET", "ebook/plan?new=7d&kb=lavoro", Value::Null)
        .await;
    let paths: Vec<String> = table(&body).into_iter().map(|row| row.2).collect();
    assert_eq!(paths.len(), 40);
    assert!(old.iter().all(|rel| paths.contains(&rel.to_string())));
    assert_eq!(
        body["plan"]["notes"],
        json!(["Left out by [ebook] new_skip: 3 documents \
             (lavoro/n41.md, lavoro/n42.md, lavoro/n43.md)."])
    );

    st.choose(&["lavoro/n[12]*"], &[]).await;
    let body = st.new_ones("new=7d&kb=lavoro", 23).await;
    let note = body["plan"]["notes"][0].as_str().unwrap();
    assert!(note.contains(": 20 documents (lavoro/n1"), "{note}");
    assert!(note.ends_with(", …)."), "{note}");
}

/// The kb `lavoro` for the filters: one document each for a path, a tag, a
/// category and the tag that always counts, and one for none of them.
const CHOICE: &[(&str, &str)] = &[
    WORK[0],
    (
        "ponte/lavorazione/scaletta.md",
        "# La scaletta\n\nTre pilastri.\n",
    ),
    (
        "ponte/lavorazione/vecchia.md",
        "# La vecchia scaletta\n\nDue pilastri.\n",
    ),
    (
        "arco.md",
        "---\nkb-tags: bozza\n---\n# L'arco\n\nDa finire.\n",
    ),
    (
        "spesa.md",
        "---\nkb-category: appunti\n---\n# La spesa\n\nPane e chiodi.\n",
    ),
    (
        "diario.md",
        "---\nkb-tags: no-book\n---\n# Diario\n\nPioggia.\n",
    ),
];

impl Stack {
    /// `[ebook] new_skip` and `new_only` from now on.
    async fn choose(&self, skip: &[&str], only: &[&str]) {
        let entries = |all: &[&str]| all.iter().map(|entry| entry.to_string()).collect();
        let mut config = self.handles.config.write().await;
        let ebook = config.ebook.as_mut().unwrap();
        (ebook.new_skip, ebook.new_only) = (entries(skip), entries(only));
    }

    /// The paths in the plan of what is new in `lavoro`, and its notes.
    async fn chosen(&self, more: &str) -> (Vec<String>, String) {
        let route = format!("ebook/plan?new=7d&kb=lavoro{more}");
        let (status, body) = self.ask("GET", &route, Value::Null).await;
        assert_eq!(status, 200, "{body}");
        let mut paths: Vec<String> = table(&body).into_iter().map(|row| row.2).collect();
        paths.sort();
        let notes = body["plan"]["notes"].as_array().unwrap();
        let notes: Vec<&str> = notes.iter().map(|note| note.as_str().unwrap()).collect();
        (paths, notes.join("\n"))
    }
}

/// A daemon with [`CHOICE`], all of it new but `vecchia.md`.
async fn choosing(ebook: &str) -> Stack {
    let st = boot_beside(ebook, CHOICE).await;
    st.new_ones("new=7d&kb=lavoro&all=1", 5).await;
    st.seen_days_ago("lavoro", "ponte/lavorazione/vecchia.md", 30);
    common::poll_until("the diary is new too", || async {
        let (_, notes) = st.chosen("").await;
        notes.contains("lavoro/diario.md").then_some(())
    })
    .await;
    st
}

#[tokio::test]
async fn the_settings_choose_what_goes_into_a_book_of_what_is_new() {
    let st = choosing("").await;
    let (paths, notes) = st.chosen("").await;
    let all_of_it = [
        "arco.md",
        "piano.md",
        "ponte/lavorazione/scaletta.md",
        "spesa.md",
    ];
    assert_eq!(paths, all_of_it);
    assert_eq!(
        notes,
        "Left out by the tag no-book: 1 document (lavoro/diario.md)."
    );

    st.choose(
        &["lavoro/**/lavorazione/**", "tag:bozza", "category:appunti"],
        &[],
    )
    .await;
    let (paths, notes) = st.chosen("").await;
    assert_eq!(paths, ["piano.md"]);
    // Without the old one, which no rule had to leave out.
    assert_eq!(
        notes,
        "Left out by [ebook] new_skip and the tag no-book: 4 documents (lavoro/arco.md, \
         lavoro/diario.md, lavoro/ponte/lavorazione/scaletta.md, lavoro/spesa.md)."
    );
    let (paths, notes) = st.chosen("&all=1").await;
    assert_eq!(paths, all_of_it, "all but the one that says so itself");
    assert!(notes.contains("the tag no-book: 1 document"), "{notes}");

    st.choose(&["tag:bozza"], &["lavoro/*.md", "tag:bozza"])
        .await;
    let (paths, notes) = st.chosen("").await;
    assert_eq!(paths, ["piano.md", "spesa.md"], "skip wins");
    assert!(
        notes.contains("new_skip, [ebook] new_only and the tag no-book: 3 documents"),
        "{notes}"
    );

    // Nothing left is nothing new, and it is said why.
    st.choose(&[], &["libri/**"]).await;
    let route = "ebook/plan?new=7d&kb=lavoro";
    let (status, body) = st.ask("GET", route, Value::Null).await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["type"], "urn:kb:errors:nothing-new");
    let detail = body["detail"].as_str().unwrap();
    assert!(
        detail.contains("Left out by [ebook] new_only") && detail.contains("5 documents"),
        "{detail}"
    );

    // A daemon starts with a mistake in its settings; the book does not hold
    // what was meant to stay out.
    st.choose(&["bozza"], &[]).await;
    let (status, body) = st.ask("GET", route, Value::Null).await;
    assert_eq!(status, 409, "{body}");
    let detail = body["detail"].as_str().unwrap();
    assert!(detail.contains("new_skip") && detail.contains("`bozza`"));
}

#[tokio::test]
async fn a_kept_book_of_what_is_new_stays_as_it_was_asked_for() {
    let library = Library::default();
    let (_dir, _file, keys) = keys(&library.open().await, TOKEN);
    let st = choosing(&keys).await;
    st.choose(&["tag:bozza"], &[]).await;
    let send = |all: bool| {
        let body = json!({ "new": "7d", "kb": "lavoro", "all": all, "keep": true });
        st.ask("POST", "ebook/send", body)
    };
    let (status, sent) = send(false).await;
    assert_eq!(status, 200, "{sent}");
    let notes = sent["notes"].to_string();
    assert!(notes.contains("lavoro/arco.md"), "{notes}");
    let filtered = library.last();
    assert!(!filtered.text.contains("Da finire"), "{}", filtered.text);

    // Another choice is a change of the book, as another text is.
    st.choose(&[], &[]).await;
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 15).await;
    assert_eq!(library.sends(), 2);
    let chosen = library.last();
    assert!(chosen.text.contains("Da finire"), "{}", chosen.text);
    assert_eq!(chosen.key, filtered.key);

    st.choose(&["tag:bozza"], &[]).await;
    let (_, sent) = send(true).await;
    let notes = sent["notes"].to_string();
    assert!(!notes.contains("lavoro/arco.md"), "{notes}");
    let whole = library.last();
    assert!(whole.text.contains("Da finire"), "{}", whole.text);
    assert_eq!(whole.key, filtered.key, "the same book");

    let plan = st.tmp.path().join("work/piano.md");
    std::fs::write(plan, "# Il piano\n\nPrima il ponte.\n").unwrap();
    let mut clock = Clock::new();
    clock.at(&st, 0).await;
    clock.at(&st, 15).await;
    assert_eq!(library.sends(), 4);
    let again = library.last();
    assert!(again.text.contains("Prima il ponte"), "{}", again.text);
    assert!(again.text.contains("Da finire"), "{}", again.text);
}
