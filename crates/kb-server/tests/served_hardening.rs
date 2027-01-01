//! What the daemon hands out outside the `/api` layers, and how: framing
//! headers on the SPA's pages, the permalink shell's corpus lookup, the files
//! an artifact host serves, and the scrub on reads that leave the machine.
//!
//! Boots the real router over one small corpus. Every request comes from a
//! loopback socket; `X-Forwarded-For` with a documentation address is what
//! makes a caller remote.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, OutboundSection, RegexRule, UiSection,
};
use kb_core::ids::ArtifactId;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

const TOKEN: &str = "test-token-fixture-deadbeef";
const REMOTE: &str = "203.0.113.9";
const SHELL: &str = "<!doctype html><html><head><title>kb</title></head>\
                     <body><div id=\"root\"></div></body></html>";
/// 36 distinct characters: only the transcript scrub's entropy layer hides it.
const HIGH_ENTROPY: &str = "abcdefghijklmnopqrstuvwxyz0123456789";
const SESSION_FILE: &str = "session-20260601T100000Z-sess-hardening-001.html";

struct Fx {
    _tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
    source: PathBuf,
    client: reqwest::Client,
}

fn doc_html(prompt: &str, line: &str) -> String {
    format!(
        "<!doctype html>\n<html><head><title>Plan for Acme</title>\n\
         <meta name=\"kb-summary\" content=\"Acme in one line\">\n\
         <link rel=\"stylesheet\" href=\"_assets/style.css\"></head>\n<body><h1>Plan</h1>\n\
         <template id=\"kb-prompt\">{prompt}</template>\n<p>{line}</p>\n</body></html>\n"
    )
}

fn session_html() -> String {
    let jsonl = format!(
        "{{\"type\":\"user\",\"sessionId\":\"sess-hardening-001\",\
         \"timestamp\":\"2026-06-01T10:00:00Z\",\
         \"message\":{{\"role\":\"user\",\"content\":\"blob {HIGH_ENTROPY} end\"}}}}\n"
    );
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\n\
         <title>Session transcript 20260601T100000Z</title>\n\
         <meta name=\"kb-category\" content=\"memory-session\">\n\
         <meta name=\"kb-session\" content=\"sess-hardening-001\">\n</head><body>\n\
         <pre>{jsonl}</pre>\n</body></html>\n"
    )
}

const NOTES_MD: &str = "# Notes\n\nUse `<script>` at Acme.\n\n\
                        <template id=\"kb-prompt\">MARKDOWN PROMPT</template>\n\nLast line.\n";

fn write(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

/// One git-backed kb (`smoke`) with an outbound section, a token and an SPA
/// dist. `doc.html` has one committed version and a different working copy.
async fn boot() -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&source)
            .args([
                "-c",
                "user.email=t@kb",
                "-c",
                "user.name=kb-test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .status()
            .expect("git runs")
            .success();
        assert!(ok, "git {args:?} failed");
    };
    // `git init` is also what puts a real `.git/config` in the corpus.
    git(&["init", "-q"]);
    write(
        &source,
        "doc.html",
        &doc_html("OLD PROMPT", "first Acme line"),
    );
    git(&["add", "doc.html"]);
    git(&["commit", "-q", "-m", "first"]);
    write(
        &source,
        "doc.html",
        &doc_html("NEW PROMPT", "second Acme line"),
    );

    write(&source, "notes.md", NOTES_MD);
    write(
        &source,
        "gone.html",
        "<html><body><h1>Gone</h1></body></html>",
    );
    write(
        &source,
        ".plans/a.html",
        "<html><body><h1>Plans</h1></body></html>",
    );
    write(&source, ".plans/style.css", "h4 { color: tomato }");
    write(&source, ".plans/img/x.png", "tomato pixels");
    write(&source, ".plans/.env", "NAME=value");
    write(&source, SESSION_FILE, &session_html());
    write(&source, "_assets/style.css", "h1 { color: tomato }");
    write(&source, ".env", "NAME=value");
    write(&source, "a/plain.css", "h2 { color: tomato }");
    write(&source, "a/.secret/x.css", "h3 { color: tomato }");

    let dist = tmp.path().join("dist");
    write(&dist, "index.html", SHELL);
    write(&dist, "sketch.html", "<!doctype html><title>sketch</title>");
    write(&dist, "assets/app-1.js", "console.log(1)");

    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(
        KbName::new("smoke").unwrap(),
        KbSection {
            path: source.clone(),
            skip_patterns: Vec::new(),
            ui: UiSection::default(),
            embedding_model: None,
            reranker_model: None,
            chunked_embeddings: false,
            graph_boost: None,
            outbound: Some(OutboundSection {
                strip_kb_prompt: true,
                redactions: vec![RegexRule {
                    pattern: "Acme".to_string(),
                    replacement: "[client]".to_string(),
                }],
            }),
            atlas: None,
            templates: BTreeMap::new(),
            memory_scope: None,
            project_slugs: Vec::new(),
            default_search_category: None,
            code_url: None,
            code_repos: Default::default(),
            decay_policy: None,
            versions: Some("git".into()),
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
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        kb: kb_map,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths_and_spa(cfg, paths, Some(dist))
        .await
        .expect("serve");
    // doc, notes, gone, .plans/a, session.
    common::wait_docs_listed(addr, "smoke", 5).await;
    Fx {
        _tmp: tmp,
        addr,
        source,
        client: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
    }
}

fn id_of(rel: &str) -> String {
    ArtifactId::from_path(rel).as_str().to_string()
}

#[derive(Clone, Copy)]
enum Caller {
    /// The operator on this machine.
    Local,
    /// Another machine, no credential.
    Anonymous,
    /// Another machine with the daemon token.
    Token,
}

impl Fx {
    /// `host = None` is the daemon's own address (the parent origin).
    async fn get(&self, path: &str, host: Option<&str>, caller: Caller) -> reqwest::Response {
        let mut req = self.client.get(format!("http://{}{path}", self.addr));
        if let Some(host) = host {
            req = req.header("Host", host);
        }
        if !matches!(caller, Caller::Local) {
            req = req.header("X-Forwarded-For", REMOTE);
        }
        if matches!(caller, Caller::Token) {
            req = req.header("Authorization", format!("Bearer {TOKEN}"));
        }
        req.send().await.unwrap()
    }

    async fn text(&self, path: &str, host: Option<&str>, caller: Caller) -> String {
        let resp = self.get(path, host, caller).await;
        assert_eq!(resp.status(), 200, "GET {path} on {host:?}");
        resp.text().await.unwrap()
    }

    /// The permalink shell once its lookup has answered. The lookup has a
    /// short deadline and a slow one degrades to the plain shell, so a single
    /// request could miss the meta on a loaded machine.
    async fn shell_with_meta(&self, path: &str, caller: Caller) -> String {
        common::poll_until("the permalink shell's meta", || async {
            let body = self.text(path, None, caller).await;
            body.contains("og:title").then_some(body)
        })
        .await
    }

    async fn artifact(&self, rel: &str, path: &str, caller: Caller) -> reqwest::Response {
        let host = format!("{}.artifacts.localhost", id_of(rel));
        self.get(path, Some(&host), caller).await
    }
}

fn header(resp: &reqwest::Response, name: &str) -> Option<String> {
    resp.headers()
        .get(name)
        .map(|v| v.to_str().unwrap().to_string())
}

#[tokio::test]
async fn spa_pages_refuse_framing_and_artifact_pages_keep_their_own_policy() {
    let fx = boot().await;
    for (what, resp) in [
        ("/", fx.get("/", None, Caller::Local).await),
        ("route", fx.get("/terminals", None, Caller::Local).await),
        ("file", fx.get("/index.html", None, Caller::Local).await),
        (
            "permalink",
            fx.get("/a/smoke/doc.html", None, Caller::Local).await,
        ),
        (
            "anonymous permalink",
            fx.get("/a/smoke/doc.html", None, Caller::Anonymous).await,
        ),
        (
            "refused Host",
            fx.get("/a/smoke/doc.html", Some("attacker.example"), Caller::Local)
                .await,
        ),
    ] {
        assert_eq!(resp.status(), 200, "{what}");
        assert_eq!(
            header(&resp, "content-security-policy").as_deref(),
            Some("frame-ancestors 'none'"),
            "{what}"
        );
        assert_eq!(
            header(&resp, "x-frame-options").as_deref(),
            Some("DENY"),
            "{what}"
        );
    }

    let sketch = fx.get("/sketch.html", None, Caller::Local).await;
    assert_eq!(sketch.status(), 200);
    assert_eq!(
        header(&sketch, "content-security-policy").as_deref(),
        Some("sandbox allow-scripts; frame-ancestors 'self'")
    );
    assert_eq!(header(&sketch, "x-frame-options"), None);

    // The SPA must still be able to frame an artifact.
    let artifact = fx.artifact("doc.html", "/", Caller::Local).await;
    assert_eq!(artifact.status(), 200);
    assert_eq!(header(&artifact, "x-frame-options"), None);
    assert_eq!(
        header(&artifact, "content-security-policy").as_deref(),
        Some("frame-ancestors http://localhost:* http://127.0.0.1:*;")
    );
}

#[tokio::test]
async fn permalink_shell_shows_the_corpus_only_to_an_admitted_caller() {
    let fx = boot().await;
    let plain = fx.text("/", None, Caller::Anonymous).await;
    assert_eq!(plain, SHELL);
    let permalink = "/a/smoke/doc.html";

    // Loopback: the stored text.
    let local = fx.shell_with_meta(permalink, Caller::Local).await;
    assert!(local.contains("content=\"Plan for Acme\""), "{local}");
    assert!(local.contains("content=\"Acme in one line\""), "{local}");

    // Remote with the token: the same tags, redacted.
    let token = fx.shell_with_meta(permalink, Caller::Token).await;
    assert!(token.contains("content=\"Plan for [client]\""), "{token}");
    assert!(
        token.contains("content=\"[client] in one line\""),
        "{token}"
    );
    assert!(!token.contains("Acme"), "{token}");

    // Remote without a credential: the bytes of `/`, hit or miss.
    for path in [permalink, "/a/smoke/nope.html", "//a/smoke/doc.html"] {
        let body = fx.text(path, None, Caller::Anonymous).await;
        assert_eq!(body, plain, "{path}");
    }
    let wrong = fx
        .client
        .get(format!("http://{}{permalink}", fx.addr))
        .header("X-Forwarded-For", REMOTE)
        .header("Authorization", "Bearer wrong")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.text().await.unwrap(), plain);

    // A Host the guard refuses, a doubled slash included.
    for path in [permalink, "//a/smoke/doc.html"] {
        let body = fx.text(path, Some("attacker.example"), Caller::Local).await;
        assert_eq!(body, plain, "{path}");
    }

    // A moved document's new path is corpus data too.
    let moved = fx
        .client
        .post(format!(
            "http://{}/api/kb/smoke/docs/{}/move",
            fx.addr,
            id_of("notes.md")
        ))
        .json(&serde_json::json!({ "to": "moved/notes.md" }))
        .send()
        .await
        .unwrap();
    assert_eq!(moved.status(), 200, "{}", moved.text().await.unwrap());
    let old = "/a/smoke/notes.md";
    assert_eq!(fx.text(old, None, Caller::Anonymous).await, plain);
    let location = common::poll_until("the moved-path redirect", || async {
        let resp = fx.get(old, None, Caller::Token).await;
        (resp.status() == 301).then(|| header(&resp, "location"))
    })
    .await;
    assert_eq!(location.as_deref(), Some("/a/smoke/moved/notes.md"));
}

#[tokio::test]
async fn artifact_host_hides_dotfiles_and_excluded_files() {
    let fx = boot().await;
    let missing = fx.artifact("doc.html", "/nope.css", Caller::Local).await;
    assert_eq!(missing.status(), 404);
    let missing = missing.text().await.unwrap();

    // Before the exclusion `gone.html` is a sibling document.
    let resp = fx.artifact("doc.html", "/gone.html", Caller::Local).await;
    assert_eq!(resp.status(), 200);
    let resp = fx
        .client
        .post(format!("http://{}/api/kb/smoke/exclusions", fx.addr))
        .json(&serde_json::json!({ "path": "gone.html" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    assert!(fx.source.join(".git/config").is_file(), "fixture");
    std::os::unix::fs::symlink(fx.source.join(".env"), fx.source.join("env.txt")).unwrap();
    for path in [
        "/.git/config",
        "/.env",
        "/a/.secret/x.css",
        "/.plans/a.html",
        "/.plans/style.css",
        "/gone.html",
        // A visible name that leads to a hidden file.
        "/env.txt",
    ] {
        let resp = fx.artifact("doc.html", path, Caller::Local).await;
        assert_eq!(resp.status(), 404, "{path}");
        assert_eq!(resp.text().await.unwrap(), missing, "{path}");
    }

    // An excluded file does not open on a host of its own either.
    let resp = fx
        .get("/", Some("gone.artifacts.localhost"), Caller::Local)
        .await;
    assert_eq!(resp.status(), 404);

    for path in ["/_assets/style.css", "/a/plain.css"] {
        let resp = fx.artifact("doc.html", path, Caller::Local).await;
        assert_eq!(resp.status(), 200, "{path}");
        assert!(resp.text().await.unwrap().contains("tomato"), "{path}");
    }
}

/// The indexer reads dot-directories, so a document in one must open and load
/// its own files. Hidden names beyond its own directory stay out of reach.
#[tokio::test]
async fn an_artifact_in_a_dot_folder_opens_and_reaches_only_its_own_folder() {
    let fx = boot().await;
    for path in ["/", "/a.html"] {
        let resp = fx.artifact(".plans/a.html", path, Caller::Local).await;
        assert_eq!(resp.status(), 200, "{path}");
        assert!(
            resp.text().await.unwrap().contains("<h1>Plans</h1>"),
            "{path}"
        );
    }
    for path in [
        "/style.css",
        "/img/x.png",
        // The same file, addressed from the corpus root.
        "/.plans/style.css",
        // A shared asset further up.
        "/_assets/style.css",
    ] {
        let resp = fx.artifact(".plans/a.html", path, Caller::Local).await;
        assert_eq!(resp.status(), 200, "{path}");
        assert!(resp.text().await.unwrap().contains("tomato"), "{path}");
    }
    for path in ["/.env", "/.plans/.env", "/.git/config", "/a/.secret/x.css"] {
        let resp = fx.artifact(".plans/a.html", path, Caller::Local).await;
        assert_eq!(resp.status(), 404, "{path}");
    }
}

fn zip_entry(bytes: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
    let mut out = String::new();
    zip.by_name(name)
        .unwrap_or_else(|e| panic!("{name}: {e}"))
        .read_to_string(&mut out)
        .unwrap();
    out
}

#[tokio::test]
async fn zip_download_is_scrubbed_for_a_remote_caller_only() {
    let fx = boot().await;
    let path = "/api/kb/smoke/download";
    let local = fx.get(path, None, Caller::Local).await;
    assert_eq!(local.status(), 200);
    let local = local.bytes().await.unwrap();
    for rel in ["doc.html", "notes.md", SESSION_FILE] {
        let on_disk = std::fs::read_to_string(fx.source.join(rel)).unwrap();
        assert_eq!(zip_entry(&local, rel), on_disk, "{rel} on loopback");
    }

    let remote = fx.get(path, None, Caller::Token).await;
    assert_eq!(remote.status(), 200);
    let remote = remote.bytes().await.unwrap();
    let doc = zip_entry(&remote, "doc.html");
    assert!(!doc.contains("PROMPT") && !doc.contains("Acme"), "{doc}");
    assert!(doc.contains("<p>second [client] line</p>"), "{doc}");
    assert_eq!(
        zip_entry(&remote, "notes.md"),
        "# Notes\n\nUse `<script>` at [client].\n\n\n\nLast line.\n",
        "Markdown stays Markdown, without its prompt"
    );
    let session = zip_entry(&remote, SESSION_FILE);
    assert!(!session.contains(HIGH_ENTROPY), "{session}");
}

#[tokio::test]
async fn raw_diff_is_scrubbed_for_a_remote_caller_only() {
    let fx = boot().await;
    let path = format!(
        "/api/kb/smoke/artifacts/{}/diff?mode=raw",
        id_of("doc.html")
    );
    let hunks = |body: String| {
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["mode"], "raw");
        v["hunks"].to_string()
    };
    let local = hunks(fx.text(&path, None, Caller::Local).await);
    for text in ["OLD PROMPT", "NEW PROMPT", "first Acme", "second Acme"] {
        assert!(local.contains(text), "{text}: {local}");
    }
    let remote = hunks(fx.text(&path, None, Caller::Token).await);
    assert!(!remote.contains("PROMPT"), "{remote}");
    assert!(!remote.contains("Acme"), "{remote}");
    for text in ["first [client] line", "second [client] line"] {
        assert!(remote.contains(text), "{text}: {remote}");
    }
}

#[tokio::test]
async fn text_diff_is_redacted_for_a_remote_caller_only() {
    let fx = boot().await;
    let path = format!("/api/kb/smoke/artifacts/{}/diff", id_of("doc.html"));
    let hunks = |body: String| {
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["mode"], "text");
        v["hunks"].to_string()
    };
    let local = hunks(fx.text(&path, None, Caller::Local).await);
    for text in ["first Acme line", "second Acme line"] {
        assert!(local.contains(text), "{text}: {local}");
    }
    let remote = hunks(fx.text(&path, None, Caller::Token).await);
    assert!(!remote.contains("Acme"), "{remote}");
    for text in ["first [client] line", "second [client] line"] {
        assert!(remote.contains(text), "{text}: {remote}");
    }
}

#[tokio::test]
async fn a_captured_transcript_gets_the_entropy_scrub_on_every_html_read() {
    let fx = boot().await;
    let api = format!("/api/kb/smoke/artifact/{}", id_of(SESSION_FILE));
    let local = fx.text(&api, None, Caller::Local).await;
    assert!(local.contains(HIGH_ENTROPY), "{local}");
    let remote = fx.text(&api, None, Caller::Token).await;
    assert!(!remote.contains(HIGH_ENTROPY), "{remote}");
    assert!(
        remote.contains("blob [redacted:high-entropy] end"),
        "{remote}"
    );

    // The artifact host needs no credential.
    let raw = fx.artifact(SESSION_FILE, "/?raw=1", Caller::Local).await;
    assert!(raw.text().await.unwrap().contains(HIGH_ENTROPY));
    for path in ["/", "/?raw=1"] {
        let resp = fx.artifact(SESSION_FILE, path, Caller::Anonymous).await;
        assert_eq!(resp.status(), 200, "{path}");
        let body = resp.text().await.unwrap();
        assert!(!body.contains(HIGH_ENTROPY), "{path}: {body}");
    }
}

#[tokio::test]
async fn a_comment_quoting_script_markup_stays_inside_the_data_block() {
    let fx = boot().await;
    let id = id_of("doc.html");
    let resp = fx
        .client
        .post(format!(
            "http://{}/api/kb/smoke/review/{id}/comments",
            fx.addr
        ))
        .json(&serde_json::json!({
            "body": "see <!--<script> here",
            "anchor": {"kind": "file"},
            "author": "you",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201);

    let resp = fx.artifact("doc.html", "/?cm=on", Caller::Local).await;
    assert_eq!(resp.status(), 200);
    let page = resp.text().await.unwrap();
    let start = page.find("window.__KB_COMMENTS").expect("data block");
    let block = &page[start..start + page[start..].find("</script>").unwrap()];
    assert!(!block.contains('<'), "{block}");
    assert!(
        block.contains(r"see \u003c!--\u003cscript> here"),
        "{block}"
    );
}

/// WINDOWS: the way into a window of one project or group is a page of the app,
/// also for a project named after a folder with a dot in it.
#[tokio::test]
async fn the_entry_address_of_a_window_is_the_app() {
    let fx = boot().await;
    for path in [
        "/w/p/kb",
        "/w/p/my.site",
        "/w/p/notes.md",
        "/w/g/g_0123456789ab",
    ] {
        assert_eq!(fx.text(path, None, Caller::Local).await, SHELL, "{path}");
    }
    let missing = fx.get("/w/missing.js", None, Caller::Local).await;
    assert_eq!(missing.status(), 404);
}
