//! `/api/kb/{kb}/ebook`: what a target names, what the routes answer, and the
//! send to Folio, against a local server that stands in for Folio.

mod common;

use kb_core::config::KbConfig;
use kb_core::ids::ArtifactId;
use kb_core::paths::KbPaths;
use serde_json::{json, Value};
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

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
}

/// A daemon over [`FILES`] with `ebook` as its `[ebook]` section.
async fn boot(ebook: &str) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let corpus = tmp.path().join("corpus");
    for (rel, text) in FILES {
        let file = corpus.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let cfg = KbConfig::from_toml_str(&format!(
        "[daemon]\nname = {name:?}\n\
         [defaults]\ndisable_embedder_fallback = true\n\
         [ebook]\n{ebook}\n\
         [kb.libri]\npath = {corpus:?}\n\
         [kb.libri.outbound]\n\
         redactions = [{{ pattern = \"Acme\", replacement = \"un cliente\" }}]\n"
    ))
    .unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    let documents = FILES.iter().filter(|(rel, _)| rel.ends_with(".md")).count();
    common::wait_docs_listed(addr, "libri", documents).await;
    Stack {
        tmp,
        addr,
        client: reqwest::Client::new(),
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
        json!({ "status": "created", "title": "Il faro spento", "url": SHELF, "kindle": null })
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
