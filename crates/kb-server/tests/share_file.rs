//! SHAREFILE: `POST /capture` (the Web Share Target) with a file the kb
//! cannot index, over the REAL router and a real tempdir files corpus. No
//! runner is needed: the share path never dials one. Every payload is
//! synthetic.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalFilesSection, TerminalSection,
    UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use tracing_subscriber::fmt::MakeWriter;

const MIB: usize = 1024 * 1024;
const FIXTURE_TOKEN: &str = "share-fixture-token-0123456789";

fn kb_section(path: std::path::PathBuf) -> KbSection {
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
        templates: std::collections::BTreeMap::new(),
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
    }
}

struct Stack {
    _tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
    files_root: std::path::PathBuf,
    source: std::path::PathBuf,
    cache: std::path::PathBuf,
}

struct Opts {
    enabled: bool,
    files: bool,
    token: bool,
}

async fn boot(o: Opts) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let files_root = tmp.path().join("files-corpus");
    std::fs::create_dir_all(&files_root).unwrap();
    std::fs::write(files_root.join("seed.md"), "# files seed\n\nx\n").unwrap();
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    // `files` sorts before `smoke`: the share route's default kb is the
    // FIRST configured kb, so name the capture corpus first on purpose.
    kb_map.insert(KbName::new("aaa").unwrap(), kb_section(source.clone()));
    kb_map.insert(
        KbName::new("files").unwrap(),
        kb_section(files_root.clone()),
    );
    let terminal = TerminalSection {
        enabled: o.enabled.then_some(true),
        runner_socket: Some(tmp.path().join("no-runner.sock")),
        files: o.files.then(|| TerminalFilesSection {
            kb: Some("files".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        ui: UiSection::default(),
        kb: kb_map,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        terminal,
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    if o.token {
        std::fs::create_dir_all(&paths.config).unwrap();
        std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    }
    let cache = paths.cache.clone();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    Stack {
        _tmp: tmp,
        addr,
        files_root,
        source,
        cache,
    }
}

const FULL: Opts = Opts {
    enabled: true,
    files: true,
    token: false,
};

fn png() -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend_from_slice(b"synthetic-png-body-0001");
    v
}

fn pdf() -> Vec<u8> {
    b"%PDF-1.4\nsynthetic pdf body 0002\n%%EOF\n".to_vec()
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

fn file_part(bytes: Vec<u8>, name: &str) -> reqwest::multipart::Part {
    reqwest::multipart::Part::bytes(bytes).file_name(name.to_string())
}

/// POST the share form. `origin`: None sends no Origin header.
async fn share(
    st: &Stack,
    origin: Option<&str>,
    bearer: bool,
    parts: Vec<(Vec<u8>, &str)>,
) -> reqwest::Response {
    let mut form = reqwest::multipart::Form::new()
        .text("title", "ignored title")
        .text("url", "https://example.invalid/ignored");
    for (bytes, name) in parts {
        form = form.part("files", file_part(bytes, name));
    }
    let mut req = client()
        .post(format!("http://{}/capture", st.addr))
        .multipart(form);
    if let Some(o) = origin {
        req = req.header("Origin", o);
    }
    if bearer {
        req = req.header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
    }
    req.send().await.unwrap()
}

fn same_origin(st: &Stack) -> String {
    format!("http://{}", st.addr)
}

fn location(resp: &reqwest::Response) -> String {
    assert_eq!(resp.status().as_u16(), 303, "{:?}", resp.status());
    resp.headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string()
}

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// Files under `root` other than the seed document.
fn written(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    walk(root, &mut v);
    v.retain(|p| p.file_name().and_then(|n| n.to_str()) != Some("seed.md"));
    v
}

fn assert_nothing_written(st: &Stack) {
    assert_eq!(written(&st.files_root), Vec::<std::path::PathBuf>::new());
    assert_eq!(written(&st.source), Vec::<std::path::PathBuf>::new());
}

fn kept_ids(loc: &str) -> Vec<String> {
    loc.split('&')
        .filter_map(|p| p.strip_prefix("k="))
        .map(str::to_string)
        .collect()
}

async fn kept_list(addr: std::net::SocketAddr, want: usize) -> serde_json::Value {
    common::poll_until("the kept list indexed", || async move {
        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/api/terms/files/kept?limit=200"))
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .ok()?;
        if resp.status().as_u16() != 200 {
            return None;
        }
        let v: serde_json::Value = resp.json().await.ok()?;
        (v["items"].as_array()?.len() >= want).then_some(v)
    })
    .await
}

// ------------------------------------------------------- captured tracing

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn capture() -> &'static Capture {
    static CAP: OnceLock<Capture> = OnceLock::new();
    CAP.get_or_init(|| {
        let cap = Capture::default();
        let sub = tracing_subscriber::fmt()
            .with_writer(cap.clone())
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .finish();
        let _ = tracing::subscriber::set_global_default(sub);
        cap
    })
}

// ------------------------------------------------------------------ tests

#[tokio::test]
async fn a_png_and_a_pdf_share_lands_in_the_files_corpus_and_the_kept_list() {
    let st = boot(FULL).await;
    let (p, d) = (png(), pdf());
    let resp = share(
        &st,
        Some(&same_origin(&st)),
        false,
        vec![(p.clone(), "photo.png"), (d.clone(), "paper.pdf")],
    )
    .await;
    let loc = location(&resp);
    assert!(loc.starts_with("/send-file?shared=ok&n=2&k="), "{loc}");
    let ids = kept_ids(&loc);
    assert_eq!(ids.len(), 2, "{loc}");
    // The originals and the stubs are on disk, under the share term id.
    let all = written(&st.files_root);
    let blobs: Vec<_> = all
        .iter()
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("kbblob"))
        .collect();
    assert_eq!(blobs.len(), 2, "{all:?}");
    let blob_bytes: Vec<Vec<u8>> = blobs.iter().map(|b| std::fs::read(b).unwrap()).collect();
    assert!(blob_bytes.contains(&p) && blob_bytes.contains(&d));
    assert!(all.iter().any(|p| p.to_string_lossy().contains("/share/")));
    // Nothing went to the capture corpus, and the title/url were ignored.
    assert_eq!(written(&st.source), Vec::<std::path::PathBuf>::new());
    // The ids resolve in the kept list.
    let list = kept_list(st.addr, 2).await;
    let listed: Vec<String> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect();
    for id in &ids {
        assert!(listed.contains(id), "{id} not in {listed:?}");
    }
    // A share comes from no terminal, so from no session.
    for row in list["items"].as_array().unwrap() {
        assert_eq!(row["term_id"], "share", "{row}");
        assert!(row.get("session_id").is_none(), "{row}");
    }
    // The spool is gone.
    let spool = st.cache.join("term-upload-spool");
    if spool.exists() {
        assert_eq!(std::fs::read_dir(spool).unwrap().count(), 0);
    }
}

#[tokio::test]
async fn sharing_the_same_file_twice_dedupes_to_one_id() {
    let st = boot(FULL).await;
    let o = same_origin(&st);
    let one = location(&share(&st, Some(&o), false, vec![(pdf(), "paper.pdf")]).await);
    let two = location(&share(&st, Some(&o), false, vec![(pdf(), "paper.pdf")]).await);
    assert_eq!(kept_ids(&one), kept_ids(&two));
    let blobs = written(&st.files_root)
        .into_iter()
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("kbblob"))
        .count();
    assert_eq!(blobs, 1);
}

#[tokio::test]
async fn a_foreign_or_absent_origin_is_refused_and_nothing_is_written() {
    let st = boot(FULL).await;
    // A foreign Origin, an artifact page's included, never reaches the
    // handler: the router's origin layer answers 403 first. Either way
    // nothing is written.
    for origin in ["https://evil.example", "http://zz.artifacts.localhost"] {
        let resp = share(&st, Some(origin), false, vec![(pdf(), "paper.pdf")]).await;
        assert_eq!(resp.status().as_u16(), 403, "origin {origin}");
        let body = resp.text().await.unwrap();
        assert!(
            body.contains(kb_server::middleware::ERR_ORIGIN_REFUSED),
            "origin {origin}: {body}"
        );
        assert_nothing_written(&st);
    }
    // An absent Origin passes that layer, and the terminal gate (exact,
    // present Origin) refuses it.
    let resp = share(&st, None, false, vec![(pdf(), "paper.pdf")]).await;
    assert_eq!(
        location(&resp),
        "/send-file?shared=refused&reason=not-admitted"
    );
    assert_nothing_written(&st);
}

#[tokio::test]
async fn a_bearer_token_caller_is_refused() {
    let st = boot(Opts {
        token: true,
        ..FULL
    })
    .await;
    let resp = share(
        &st,
        Some(&same_origin(&st)),
        true,
        vec![(pdf(), "paper.pdf")],
    )
    .await;
    assert_eq!(
        location(&resp),
        "/send-file?shared=refused&reason=not-admitted"
    );
    assert_nothing_written(&st);
}

#[tokio::test]
async fn files_corpus_unset_is_not_configured_and_writes_nothing() {
    let st = boot(Opts {
        files: false,
        ..FULL
    })
    .await;
    let resp = share(
        &st,
        Some(&same_origin(&st)),
        false,
        vec![(pdf(), "paper.pdf")],
    )
    .await;
    assert_eq!(
        location(&resp),
        "/send-file?shared=refused&reason=not-configured"
    );
    assert_nothing_written(&st);
}

#[tokio::test]
async fn a_disabled_terminal_tier_redirects_not_admitted_and_writes_nothing() {
    let st = boot(Opts {
        enabled: false,
        ..FULL
    })
    .await;
    let resp = share(
        &st,
        Some(&same_origin(&st)),
        false,
        vec![(pdf(), "paper.pdf")],
    )
    .await;
    assert_eq!(
        location(&resp),
        "/send-file?shared=refused&reason=not-admitted"
    );
    assert_nothing_written(&st);
}

fn big_pdf(mib: usize) -> Vec<u8> {
    let mut big = b"%PDF-1.4\n".to_vec();
    big.resize(mib * MIB, b'x');
    big
}

#[tokio::test]
async fn a_mixed_batch_keeps_the_good_file_and_reports_of() {
    let st = boot(FULL).await;
    let resp = share(
        &st,
        Some(&same_origin(&st)),
        false,
        vec![(pdf(), "small.pdf"), (big_pdf(33), "big.pdf")],
    )
    .await;
    let loc = location(&resp);
    assert!(loc.starts_with("/send-file?shared=ok&n=1&k="), "{loc}");
    assert!(loc.ends_with("&of=2&skipped=too-large"), "{loc}");
    let ids = kept_ids(&loc);
    assert_eq!(ids.len(), 1, "{loc}");
    let list = kept_list(st.addr, 1).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    let blobs: Vec<_> = written(&st.files_root)
        .into_iter()
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("kbblob"))
        .collect();
    assert_eq!(blobs.len(), 1, "{blobs:?}");
}

#[tokio::test]
async fn an_all_oversize_batch_refuses_too_large_and_writes_nothing() {
    let st = boot(FULL).await;
    for parts in [
        vec![(big_pdf(33), "big.pdf")],
        vec![(big_pdf(33), "one.pdf"), (big_pdf(33), "two.pdf")],
    ] {
        let resp = share(&st, Some(&same_origin(&st)), false, parts).await;
        assert_eq!(
            location(&resp),
            "/send-file?shared=refused&reason=too-large"
        );
        assert_nothing_written(&st);
    }
}

/// POST a multipart body with NO Content-Length (a streamed body).
async fn chunked_share(st: &Stack, payload_mib: usize) -> reqwest::Result<reqwest::Response> {
    let boundary = "kbboundary7731";
    let head = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"stream.pdf\"\r\nContent-Type: application/pdf\r\n\r\n%PDF-1.4\n"
    );
    let tail = format!("\r\n--{boundary}--\r\n");
    let chunks: Vec<Result<Vec<u8>, std::io::Error>> = std::iter::once(Ok(head.into_bytes()))
        .chain((0..payload_mib).map(|_| Ok(vec![b'x'; MIB])))
        .chain(std::iter::once(Ok(tail.into_bytes())))
        .collect();
    client()
        .post(format!("http://{}/capture", st.addr))
        .header("Origin", same_origin(st))
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(reqwest::Body::wrap_stream(futures::stream::iter(chunks)))
        .send()
        .await
}

#[tokio::test]
async fn a_chunked_overrun_redirects_too_large_and_writes_nothing() {
    let st = boot(FULL).await;
    // Over the 64 MiB combined budget, with no Content-Length to reject early.
    // The server may reset the socket after answering while the client still
    // writes; a received answer must be the redirect, and nothing is written.
    if let Ok(resp) = chunked_share(&st, 70).await {
        assert_eq!(
            location(&resp),
            "/send-file?shared=refused&reason=too-large"
        );
    }
    assert_nothing_written(&st);
    // A small chunked share still lands.
    let ok = chunked_share(&st, 1).await.unwrap();
    let loc = location(&ok);
    assert!(loc.starts_with("/send-file?shared=ok&n=1&k="), "{loc}");
}

#[tokio::test]
async fn a_chunked_overrun_on_the_api_capture_route_keeps_its_plain_error() {
    let st = boot(FULL).await;
    let boundary = "kbboundary7732";
    // 14 mapped `.md` parts of 5 MiB: each stays under the 10 MiB per-file cap
    // while the total passes the 64 MiB body limit, so the cut-off lands in the
    // multipart reader (the generic route answers 400, never a 303).
    let mut chunks: Vec<Result<Vec<u8>, std::io::Error>> = Vec::new();
    for i in 0..14 {
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"p{i}.md\"\r\n\r\n"
        );
        chunks.push(Ok(head.into_bytes()));
        for _ in 0..5 {
            chunks.push(Ok(vec![b'x'; MIB]));
        }
        chunks.push(Ok(b"\r\n".to_vec()));
    }
    chunks.push(Ok(format!("--{boundary}--\r\n").into_bytes()));
    let resp = client()
        .post(format!("http://{}/api/kb/aaa/capture", st.addr))
        .header("Origin", same_origin(&st))
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(reqwest::Body::wrap_stream(futures::stream::iter(chunks)))
        .send()
        .await;
    // The server may close the socket once it has answered; a reset is fine,
    // but an answer must be the plain 400, never the share redirect.
    if let Ok(resp) = resp {
        assert_eq!(resp.status().as_u16(), 400);
        assert!(resp.headers().get("location").is_none());
    }
}

#[tokio::test]
async fn an_indexable_share_is_unchanged_and_an_unmapped_one_is_no_longer_a_415() {
    let st = boot(Opts {
        enabled: false,
        files: false,
        token: false,
    })
    .await;
    // A `.md` share is the old capture, even with the terminal tier off.
    let resp = share(
        &st,
        None,
        false,
        vec![(b"# note\n\nbody\n".to_vec(), "note.md")],
    )
    .await;
    let loc = location(&resp);
    assert!(loc.starts_with("/?captured=aaa%3Acapture%2F"), "{loc}");
    // A `.xyz` share is the not-kept redirect, not a 415.
    let resp = share(&st, None, false, vec![(b"data".to_vec(), "thing.xyz")]).await;
    assert_eq!(
        location(&resp),
        "/send-file?shared=refused&reason=not-admitted"
    );
    // A mixed batch is a file share as a whole: the `.md` is not captured.
    let before = written(&st.source).len();
    let resp = share(
        &st,
        None,
        false,
        vec![
            (b"# n\n".to_vec(), "n2.md"),
            (b"data".to_vec(), "thing.xyz"),
        ],
    )
    .await;
    assert!(location(&resp).contains("shared=refused"));
    assert_eq!(written(&st.source).len(), before);
}

#[tokio::test]
async fn no_log_line_names_a_shared_file() {
    let cap = capture();
    let st = boot(FULL).await;
    let name = "zq-unique-share-name-7731.pdf";
    // A stored share, then a failing keep (a read-only corpus dir).
    let o = same_origin(&st);
    let ok = share(&st, Some(&o), false, vec![(pdf(), name)]).await;
    assert!(location(&ok).contains("shared=ok"));
    use std::os::unix::fs::PermissionsExt;
    let mut dirs = vec![st.files_root.clone()];
    let mut i = 0;
    while i < dirs.len() {
        for e in std::fs::read_dir(&dirs[i]).unwrap().flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            }
        }
        i += 1;
    }
    for d in &dirs {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o555)).unwrap();
    }
    let bad = share(
        &st,
        Some(&o),
        false,
        vec![(b"%PDF-1.4\nother bytes\n".to_vec(), name)],
    )
    .await;
    // Running as root ignores the read-only dirs, so the keep succeeds and
    // there is no failure to observe; otherwise it must be the refused page.
    let root = std::fs::metadata("/proc/self").map(|m| {
        use std::os::unix::fs::MetadataExt;
        m.uid() == 0
    });
    if root.unwrap_or(false) {
        assert!(location(&bad).contains("shared="));
    } else {
        assert_eq!(location(&bad), "/send-file?shared=refused&reason=failed");
    }
    for d in &dirs {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let text = String::from_utf8_lossy(&cap.0.lock().unwrap()).to_string();
    assert!(!text.contains("zq-unique-share-name-7731"), "{text}");
}

#[tokio::test]
async fn an_over_budget_request_lands_on_the_too_large_page() {
    let st = boot(FULL).await;
    // 65 MiB in one part: over the 64 MiB combined budget by Content-Length.
    let mut big = b"%PDF-1.4\n".to_vec();
    big.resize(65 * MIB, b'x');
    let resp = share(
        &st,
        Some(&same_origin(&st)),
        false,
        vec![(big, "movie.pdf")],
    )
    .await;
    assert_eq!(
        location(&resp),
        "/send-file?shared=refused&reason=too-large"
    );
    assert_nothing_written(&st);
}
