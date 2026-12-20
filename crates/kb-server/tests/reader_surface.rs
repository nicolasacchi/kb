//! The reader surface (`[reader]`) as it is mounted in the REAL router.
//!
//! The reader is a second trust boundary beside the operator tier, so every
//! property that matters is pinned here against `build_router`, over raw
//! HTTP/1.1 with an attacker-chosen `Host`, never against a hand-built
//! miniature (the lesson of `host_guard_router.rs`). Every request originates
//! from a LOOPBACK peer: the reader must give that peer no bypass.
//!
//! Hostnames in this file are `reader.example.com` / `kb.example.com`.

mod common;

use kb_core::config::{
    CaptureSection, DaemonSection, DefaultsSection, KbConfig, KbSection, OutboundSection,
    ReaderSection, RegexRule, ServerSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::reader_tokens;
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

const READER_HOST: &str = "reader.example.com";
const PARENT_HOST: &str = "kb.example.com";
/// The operator's bearer, written to the daemon's token file so `/api` would
/// admit it from a non-loopback peer. It must buy NOTHING on the reader Host.
const OPERATOR_BEARER: &str = "operator-bearer-fixture-0123456789";
const SPA_MARKER: &str = "SPA-SHELL-MARKER-DO-NOT-LEAK";

// ---------------------------------------------------------------- fixture ----

fn kb_section(path: PathBuf) -> KbSection {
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
        reconcile_secs: None,
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    }
}

#[derive(Clone)]
struct Opts {
    reader_enabled: bool,
    rate_per_minute: u32,
    fail_per_minute: u32,
    max_doc_bytes: u64,
    page_size: usize,
    spa: bool,
    wait_for_index: bool,
    /// `[reader] unsafe_allow_personal_corpora`: waives the CONFIG-time
    /// refusals, leaving only the request-time floor.
    unsafe_personal: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            reader_enabled: true,
            rate_per_minute: 1000,
            fail_per_minute: 1000,
            max_doc_bytes: 20_000,
            page_size: 2,
            spa: false,
            wait_for_index: true,
            unsafe_personal: false,
        }
    }
}

struct Fx {
    tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
    tokens_dir: PathBuf,
    /// The daemon's state directory (last-use is persisted here).
    state_dir: PathBuf,
    /// Live token, grants pub + the personal corpora (which must still 404).
    good: String,
    good_id: String,
    expired: String,
    revoked: String,
    /// title -> doc id, for the `pub` corpus.
    pub_ids: BTreeMap<String, String>,
    other_id: String,
}

fn write_doc(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

const PROMPT_TAG: &str = "kb-prompt";

fn alpha_html() -> String {
    format!(
        r##"<!doctype html><html><head><title>Alpha Report</title>
<style>body{{color:red}}</style><script>window.LEAK_SCRIPT=1</script></head>
<body onload="LEAK_ONLOAD()"><template id="{PROMPT_TAG}">PROMPT-LEAK-MARKER</template>
<h1 id="intro">Alpha Report</h1>
<p>Contact SECRET-123 now. The zebrafish appears here.</p>
<p><a href="beta.html#part">to beta</a> <a href="https://evil.example/x">external site</a>
<a href="#intro">top</a> <a href="gone.html">gone link</a></p>
<svg><text>SVG-LEAK-TEXT</text></svg><img src="https://evil.example/t.png" alt="remote">
<h2 id="part">Part</h2><p onclick="LEAK_CLICK()">tail</p></body></html>"##
    )
}

async fn boot(opts: Opts) -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();

    let pub_dir = root.join("pub-src");
    write_doc(&pub_dir, "alpha.html", &alpha_html());
    write_doc(
        &pub_dir,
        "beta.html",
        "<html><head><title>Beta Notes</title></head><body><h1>Beta Notes</h1><p>second doc</p></body></html>",
    );
    write_doc(
        &pub_dir,
        "gamma.md",
        "# Gamma Markdown\n\nA markdown doc with a [link](beta.html) and a zebrafish.\n",
    );
    write_doc(
        &pub_dir,
        "sub/delta.html",
        "<html><head><title>Delta Nested</title></head><body><h1>Delta Nested</h1><p>nested</p></body></html>",
    );
    write_doc(
        &pub_dir,
        "big.html",
        &format!(
            "<html><head><title>Big Document</title></head><body><p>{}</p></body></html>",
            "word ".repeat(10_000)
        ),
    );
    let other_dir = root.join("other-src");
    write_doc(
        &other_dir,
        "other.html",
        "<html><head><title>Other Secret Doc</title></head><body><p>OTHER-CORPUS-MARKER zebrafish</p></body></html>",
    );
    let mem_dir = root.join("memory-src");
    write_doc(
        &mem_dir,
        "mem.html",
        "<html><head><title>Memory Secret Doc</title></head><body><p>MEMORY-CORPUS-MARKER zebrafish</p></body></html>",
    );
    // A memory-scope corpus with a NEUTRAL name, so the request-time floor is
    // pinned by its scope and not by what it is called.
    let scoped_dir = root.join("scoped-src");
    write_doc(
        &scoped_dir,
        "sc.html",
        "<html><head><title>Scoped Secret Doc</title></head><body><p>SCOPED-CORPUS-MARKER zebrafish</p></body></html>",
    );
    let sess_dir = root.join("sessions-src");
    write_doc(
        &sess_dir,
        "s.html",
        "<html><head><title>Session Secret Doc</title></head><body><p>SESSIONS-CORPUS-MARKER zebrafish</p></body></html>",
    );

    let mut pub_sec = kb_section(pub_dir);
    pub_sec.outbound = Some(OutboundSection {
        strip_kb_prompt: false,
        redactions: vec![RegexRule {
            pattern: r"SECRET-\d+".to_string(),
            replacement: "[redacted]".to_string(),
        }],
    });
    let mut mem_sec = kb_section(mem_dir);
    mem_sec.memory_scope = Some("global".to_string());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    let mut scoped_sec = kb_section(scoped_dir);
    scoped_sec.memory_scope = Some("global".to_string());
    kb_map.insert(KbName::new("memory-notes").unwrap(), mem_sec);
    kb_map.insert(KbName::new("scoped").unwrap(), scoped_sec);
    kb_map.insert(KbName::new("other").unwrap(), kb_section(other_dir));
    kb_map.insert(KbName::new("pub").unwrap(), pub_sec);
    kb_map.insert(KbName::new("sessions").unwrap(), kb_section(sess_dir));

    let tokens_dir = root.join("reader-tokens");
    let reader = if opts.reader_enabled {
        ReaderSection {
            enabled: true,
            hostname: READER_HOST.to_string(),
            // The ceiling LISTS the personal corpora on purpose: they must
            // still 404 (the request-time refusal), not merely fail config
            // validation. `other` is deliberately NOT listed.
            corpora: vec![
                "pub".into(),
                "memory-notes".into(),
                "sessions".into(),
                "scoped".into(),
            ],
            unsafe_allow_personal_corpora: opts.unsafe_personal,
            tokens_dir: tokens_dir.to_string_lossy().into_owned(),
            page_size: opts.page_size,
            max_doc_bytes: opts.max_doc_bytes,
            rate_per_minute: opts.rate_per_minute,
            fail_per_minute: opts.fail_per_minute,
            ..Default::default()
        }
    } else {
        ReaderSection::default()
    };

    let server = ServerSection {
        capture: Some(CaptureSection {
            default_kb: Some("other".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let daemon_name = format!("test-{}", root.file_name().unwrap().to_string_lossy());
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        server,
        ui: UiSection::default(),
        kb: kb_map,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        reader,
        ..Default::default()
    };

    let paths = KbPaths::rooted_at(&root, daemon_name);
    let state_dir = paths.state.clone();
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), OPERATOR_BEARER).unwrap();

    // Tokens: one live, one already expired, one live-then-revoked on disk.
    let now = chrono::Utc::now().timestamp();
    let kbs = vec![
        "pub".to_string(),
        "other".to_string(),
        "memory-notes".into(),
        "sessions".into(),
        "scoped".into(),
    ];
    let (good, good_rec) = reader_tokens::issue("device", kbs.clone(), now, now + 86_400).unwrap();
    let (expired, expired_rec) =
        reader_tokens::issue("old", kbs.clone(), now - 200, now - 100).unwrap();
    let (revoked, mut revoked_rec) = reader_tokens::issue("lost", kbs, now, now + 86_400).unwrap();
    revoked_rec.revoked = true;
    revoked_rec.revoked_at = Some(now);
    for r in [&good_rec, &expired_rec, &revoked_rec] {
        reader_tokens::write_record(&tokens_dir, r).unwrap();
    }

    let spa_dist = if opts.spa {
        let d = root.join("spa");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("index.html"),
            format!("<!doctype html><html><body>{SPA_MARKER}</body></html>"),
        )
        .unwrap();
        Some(d)
    } else {
        None
    };
    let (addr, _task) = kb_server::serve_on_random_port_with_paths_and_spa(cfg, paths, spa_dist)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;

    let mut pub_ids = BTreeMap::new();
    let mut other_id = String::new();
    if opts.wait_for_index {
        common::wait_docs_listed(addr, "pub", 5).await;
        common::wait_docs_listed(addr, "other", 1).await;
        for (title, id) in api_titles(addr, "pub").await {
            pub_ids.insert(title, id);
        }
        other_id = api_titles(addr, "other")
            .await
            .into_values()
            .next()
            .unwrap();
    }
    Fx {
        tmp,
        addr,
        tokens_dir,
        state_dir,
        good,
        good_id: good_rec.id,
        expired,
        revoked,
        pub_ids,
        other_id,
    }
}

async fn api_titles(addr: std::net::SocketAddr, kb: &str) -> BTreeMap<String, String> {
    let docs: Vec<serde_json::Value> = reqwest::Client::new()
        .get(format!("http://{addr}/api/kb/{kb}/docs?limit=200"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    docs.iter()
        .map(|d| {
            (
                d["title"].as_str().unwrap_or("").to_string(),
                d["id"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

// ------------------------------------------------------------------- http ----

#[derive(Debug, Clone, PartialEq, Eq)]
struct Resp {
    status: u16,
    /// Lower-cased names, `date` removed (the only legitimately varying one).
    headers: Vec<(String, String)>,
    body: String,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    fn raw_headers(&self) -> String {
        self.headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn dechunk(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(pos) = rest.windows(2).position(|w| w == b"\r\n") {
        let size =
            usize::from_str_radix(std::str::from_utf8(&rest[..pos]).unwrap_or("0").trim(), 16)
                .unwrap_or(0);
        if size == 0 {
            break;
        }
        let start = pos + 2;
        if start + size > rest.len() {
            break;
        }
        out.extend_from_slice(&rest[start..start + size]);
        rest = &rest[(start + size + 2).min(rest.len())..];
    }
    out
}

async fn send(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    host: &str,
    extra: &[(&str, &str)],
) -> Resp {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n");
    for (k, v) in extra {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("Content-Length: 0\r\nConnection: close\r\n\r\n");
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(buf.len());
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let raw_body = if split + 4 <= buf.len() {
        &buf[split + 4..]
    } else {
        &[][..]
    };
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .filter(|(k, _)| k != "date")
        .collect();
    headers.sort();
    let chunked = headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.contains("chunked"));
    let body_bytes = if chunked {
        dechunk(raw_body)
    } else {
        raw_body.to_vec()
    };
    Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&body_bytes).into_owned(),
    }
}

async fn get(fx: &Fx, path: &str) -> Resp {
    send(fx.addr, "GET", path, READER_HOST, &[]).await
}

fn r(token: &str, tail: &str) -> String {
    format!("/r/{token}{tail}")
}

/// Resolve `href` against `base` (an absolute path, maybe with a query) the
/// way a browser does for same-origin relative references.
fn resolve(base: &str, href: &str) -> String {
    let href = href.replace("&amp;", "&");
    let href = href.split('#').next().unwrap_or("");
    let base_path = base.split('?').next().unwrap_or("");
    if href.is_empty() {
        return base_path.to_string();
    }
    let (hp, hq) = match href.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (href, None),
    };
    let mut segs: Vec<&str> = if hp.starts_with('/') {
        Vec::new()
    } else {
        let dir = &base_path[..base_path.rfind('/').map(|i| i + 1).unwrap_or(0)];
        dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    let mut trailing = hp.ends_with('/');
    if hp.is_empty() {
        trailing = base_path.ends_with('/');
    }
    for s in hp.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    if hp.ends_with("/.") || hp.ends_with("/..") || hp == "." || hp == ".." {
        trailing = true;
    }
    let mut out = format!("/{}", segs.join("/"));
    if trailing && !out.ends_with('/') {
        out.push('/');
    }
    if let Some(q) = hq {
        out.push('?');
        out.push_str(q);
    }
    out
}

fn links_in(body: &str) -> Vec<String> {
    let re = regex::Regex::new(r#"(?:href|action)="([^"]*)""#).unwrap();
    re.captures_iter(body).map(|c| c[1].to_string()).collect()
}

fn assert_uniform_404(resp: &Resp, what: &str) {
    assert_eq!(resp.status, 404, "{what}: {resp:?}");
    assert!(
        resp.body.is_empty(),
        "{what}: refusal must have an empty body: {resp:?}"
    );
}

// ------------------------------------------------------------------ tests ----

#[tokio::test]
async fn reader_disabled_by_default_404() {
    let fx = boot(Opts {
        reader_enabled: false,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // With no `[reader]` the reader Host is just an unknown Host: a reader
    // path behaves exactly like any other unmatched path on that Host.
    let probe = send(fx.addr, "GET", &r(&fx.good, "/"), READER_HOST, &[]).await;
    let baseline = send(fx.addr, "GET", "/no-such-page/", READER_HOST, &[]).await;
    assert_eq!(probe.status, baseline.status, "{probe:?} vs {baseline:?}");
    assert_eq!(probe.body, baseline.body);
    assert!(!probe.body.contains("Library"), "{probe:?}");
}

#[tokio::test]
async fn valid_token_home_lists_only_allowed_corpora() {
    let fx = boot(Opts::default()).await;
    let home = get(&fx, &r(&fx.good, "/")).await;
    assert_eq!(home.status, 200, "{home:?}");
    assert!(home.body.contains("Library"));
    assert!(home.body.contains(">pub<"), "{}", home.body);
    // Not in the ceiling, memory-scoped, and sessions: never named, counted
    // or sampled, even though the token itself names them all.
    for hidden in [
        ">other<",
        "memory-notes",
        "sessions",
        "Other Secret Doc",
        "Memory Secret Doc",
        "Session Secret Doc",
    ] {
        assert!(
            !home.body.contains(hidden),
            "`{hidden}` leaked onto the home page: {}",
            home.body
        );
    }
    assert!(
        home.body.contains("5 documents"),
        "count derives from the grant only: {}",
        home.body
    );
    assert!(home.body.contains("Alpha Report") || home.body.contains("Beta Notes"));
}

#[tokio::test]
async fn bad_token_404_identical_to_unknown_path() {
    let fx = boot(Opts::default()).await;
    let unknown_path = send(fx.addr, "GET", "/nothing/here", READER_HOST, &[]).await;
    assert_uniform_404(&unknown_path, "unknown path");
    let wrong_shape = get(&fx, "/r/short/").await;
    let wrong_token = get(&fx, &r(&format!("kbr_{}", "A".repeat(43)), "/")).await;
    let valid_unknown_route = get(&fx, &r(&fx.good, "/zzz/qqq")).await;
    let post = send(fx.addr, "POST", &r(&fx.good, "/"), READER_HOST, &[]).await;
    for (what, resp) in [
        ("short token", &wrong_shape),
        ("well-formed but unknown token", &wrong_token),
        ("valid token, unknown route", &valid_unknown_route),
    ] {
        assert_eq!(
            resp, &unknown_path,
            "{what} must be byte-identical to an unknown path"
        );
    }
    assert_uniform_404(&post, "POST");
    assert_eq!(
        post.headers, unknown_path.headers,
        "POST must carry the same refusal"
    );
}

#[tokio::test]
async fn expired_token_404() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let baseline = get(&fx, &r(&format!("kbr_{}", "B".repeat(43)), "/")).await;
    let resp = get(&fx, &r(&fx.expired, "/")).await;
    assert_eq!(resp, baseline);
    assert_uniform_404(&resp, "expired");
    // The live token next to it still works, so the 404 above is the expiry
    // check and not a broken store.
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
}

#[tokio::test]
async fn revoked_token_404_after_file_reload() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // The fixture wrote `revoked` already revoked: refused.
    assert_uniform_404(&get(&fx, &r(&fx.revoked, "/")).await, "revoked at boot");
    // Revoke the LIVE token the way the CLI does: tmp + rename-replace over
    // the existing record. The daemon must notice within its re-stat window
    // (a bind-mounted single file would have kept the old inode).
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
    let now = chrono::Utc::now().timestamp();
    let rec = reader_tokens::revoke(&fx.tokens_dir, &fx.good_id, now).unwrap();
    assert!(rec.revoked);
    let fxr = &fx;
    common::poll_until("the revoked token to stop working", || async move {
        let resp = get(fxr, &r(&fxr.good, "/")).await;
        (resp.status == 404).then_some(())
    })
    .await;
    assert_uniform_404(&get(&fx, &r(&fx.good, "/")).await, "revoked after reload");
}

#[tokio::test]
async fn corrupt_record_fails_closed_then_recovers() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
    let bad = fx.tokens_dir.join("deadbeef.json");
    std::fs::write(&bad, b"{ this is not json").unwrap();
    let fxr = &fx;
    common::poll_until("an unparsable record to deny every token", || async move {
        (get(fxr, &r(&fxr.good, "/")).await.status == 404).then_some(())
    })
    .await;
    std::fs::remove_file(&bad).unwrap();
    common::poll_until("the store to recover once repaired", || async move {
        (get(fxr, &r(&fxr.good, "/")).await.status == 200).then_some(())
    })
    .await;
}

#[tokio::test]
async fn non_allowlisted_corpus_404_same_body_as_missing_kb() {
    let fx = boot(Opts::default()).await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    assert_uniform_404(&missing, "missing kb");
    // `other` exists, the token names it, but it is outside `[reader] corpora`.
    for tail in [
        "/k/other/".to_string(),
        "/k/other".to_string(),
        "/k/other/search?q=zebrafish".to_string(),
        format!("/k/other/d/{}", fx.other_id),
    ] {
        let resp = get(&fx, &r(&fx.good, &tail)).await;
        assert_eq!(resp, missing, "{tail}");
    }
}

#[tokio::test]
async fn memory_corpus_404_even_if_listed() {
    let fx = boot(Opts::default()).await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    for tail in ["/k/memory-notes/", "/k/memory-notes/search?q=zebrafish"] {
        assert_eq!(get(&fx, &r(&fx.good, tail)).await, missing, "{tail}");
    }
    let home = get(&fx, &r(&fx.good, "/")).await;
    assert!(!home.body.contains("memory-notes") && !home.body.contains("MEMORY-CORPUS"));
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn memory_scope_corpus_with_a_neutral_name_404_even_if_listed() {
    // Layer 1 (config): the scope alone drops `scoped` from the ceiling.
    let fx = boot(Opts::default()).await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    assert_eq!(get(&fx, &r(&fx.good, "/k/scoped/")).await, missing);
    // Layer 2 (request time): even with every config refusal waived, a corpus
    // that carries `memory_scope` is never granted. Canary 04 removes THIS
    // check and expects this test to fail.
    let fx = boot(Opts {
        unsafe_personal: true,
        ..Opts::default()
    })
    .await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    for tail in ["/k/scoped/", "/k/scoped/search?q=zebrafish"] {
        assert_eq!(get(&fx, &r(&fx.good, tail)).await, missing, "{tail}");
    }
    let home = get(&fx, &r(&fx.good, "/")).await;
    assert_eq!(home.status, 200, "pub is still granted");
    assert!(
        !home.body.contains("scoped") && !home.body.contains("SCOPED-CORPUS"),
        "{}",
        home.body
    );
}

#[tokio::test]
async fn sessions_corpus_404_even_if_listed() {
    let fx = boot(Opts::default()).await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    for tail in ["/k/sessions/", "/k/sessions/search?q=zebrafish"] {
        assert_eq!(get(&fx, &r(&fx.good, tail)).await, missing, "{tail}");
    }
    let home = get(&fx, &r(&fx.good, "/")).await;
    assert!(!home.body.contains("sessions") && !home.body.contains("SESSIONS-CORPUS"));
}

#[tokio::test]
async fn post_put_delete_patch_rejected_on_every_reader_path() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let paths = [
        r(&fx.good, "/"),
        r(&fx.good, "/k/pub/"),
        r(&fx.good, "/k/pub/search?q=zebrafish"),
        r(&fx.good, &format!("/k/pub/d/{id}")),
        "/r/x/".to_string(),
    ];
    for method in ["POST", "PUT", "DELETE", "PATCH"] {
        for path in &paths {
            // Same-origin Origin header, the shape a form POST would carry.
            let origin = format!("https://{READER_HOST}");
            for extra in [vec![], vec![("Origin", origin.as_str())]] {
                let resp = send(fx.addr, method, path, READER_HOST, &extra).await;
                assert!(
                    (400..500).contains(&resp.status),
                    "{method} {path} must be refused, got {}: {resp:?}",
                    resp.status
                );
                assert!(!resp.body.contains("Beta Notes") && !resp.body.contains("Library"));
            }
        }
    }
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn api_unreachable_on_reader_host_even_with_valid_bearer() {
    let fx = boot(Opts::default()).await;
    let bearer = format!("Bearer {OPERATOR_BEARER}");
    for (method, path) in [
        ("GET", "/api/kbs"),
        ("GET", "/api/identity"),
        ("GET", "/api/kb/pub/docs"),
        ("GET", "/metrics"),
        ("POST", "/capture"),
    ] {
        let resp = send(
            fx.addr,
            method,
            path,
            READER_HOST,
            &[
                ("Authorization", bearer.as_str()),
                ("X-Kb-Token", OPERATOR_BEARER),
            ],
        )
        .await;
        assert_eq!(
            resp.status, 403,
            "{method} {path} on the reader Host: {resp:?}"
        );
        assert!(
            resp.body.contains(kb_server::middleware::ERR_HOST_REFUSED),
            "{method} {path}: {resp:?}"
        );
        assert!(!resp.body.contains("pub"), "{resp:?}");
        // The refusal must come from the reader branch of `host_guard`, not
        // from the generic "not in this daemon's allowlist" one.
        assert!(
            resp.body.contains("reader origin"),
            "{method} {path}: wrong refusal: {resp:?}"
        );
    }
    // A reader token in the Authorization slot buys nothing either.
    let tok = format!("Bearer {}", fx.good);
    let resp = send(
        fx.addr,
        "GET",
        "/api/kbs",
        READER_HOST,
        &[("Authorization", tok.as_str())],
    )
    .await;
    assert_eq!(resp.status, 403);
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn spa_shell_not_served_on_reader_host() {
    let fx = boot(Opts {
        spa: true,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // Sanity: the shell IS served on another Host, so absence below means
    // something.
    let parent = send(fx.addr, "GET", "/", PARENT_HOST, &[]).await;
    assert!(parent.body.contains(SPA_MARKER), "{parent:?}");
    for path in [
        "/",
        "/index.html",
        "/assets/app.js",
        "/a/pub/alpha.html",
        "/some/spa/route",
        "/r/",
    ] {
        let resp = send(fx.addr, "GET", path, READER_HOST, &[]).await;
        assert_uniform_404(&resp, path);
        assert!(!resp.body.contains(SPA_MARKER));
    }
}

#[tokio::test]
async fn reader_paths_404_on_parent_host() {
    let fx = boot(Opts {
        spa: true,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // On any other Host the reader is not there: `/r/<token>/` is whatever
    // the SPA fallback made of any unknown path before this feature existed.
    let reader_path = send(fx.addr, "GET", &r(&fx.good, "/"), PARENT_HOST, &[]).await;
    let other_path = send(fx.addr, "GET", "/zz/qq/", PARENT_HOST, &[]).await;
    assert_eq!(reader_path.status, other_path.status);
    assert_eq!(reader_path.body, other_path.body);
    assert!(!reader_path.body.contains("Library"));
    assert_ne!(
        reader_path.header("content-security-policy"),
        Some(kb_server::routes::reader::READER_CSP),
        "no reader headers off the reader Host"
    );
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn loopback_peer_gets_no_bypass() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // Every request here comes from 127.0.0.1. /api would admit it as the
    // operator; the reader treats it as an ordinary anonymous client.
    for extra in [
        vec![],
        vec![("X-Forwarded-For", "127.0.0.1")],
        vec![("X-Forwarded-For", "::1")],
    ] {
        let no_token = send(fx.addr, "GET", "/r/", READER_HOST, &extra).await;
        assert_uniform_404(&no_token, "loopback without a token");
        let home = send(fx.addr, "GET", "/", READER_HOST, &extra).await;
        assert_uniform_404(&home, "loopback home");
    }
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn remote_user_header_ignored() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let bad = format!("kbr_{}", "C".repeat(43));
    for hdr in [
        ("Remote-User", "operator"),
        ("X-Kb-Token", OPERATOR_BEARER),
        ("Authorization", "Bearer x"),
    ] {
        let resp = send(fx.addr, "GET", &r(&bad, "/"), READER_HOST, &[hdr]).await;
        assert_uniform_404(&resp, hdr.0);
    }
    // And a good token is unchanged by them.
    let plain = get(&fx, &r(&fx.good, "/")).await;
    let with = send(
        fx.addr,
        "GET",
        &r(&fx.good, "/"),
        READER_HOST,
        &[("Remote-User", "someone-else")],
    )
    .await;
    assert_eq!(plain, with);
}

#[tokio::test]
async fn token_never_echoed_in_body_or_headers() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Alpha Report").unwrap().clone();
    let secret = &fx.good[reader_tokens::TOKEN_PREFIX.len()..];
    // Every route, with and without the trailing slash, plus the refusals.
    // (`/r/<token>` itself is the one URL whose RELATIVE links must name the
    // token segment, so it is checked separately below.)
    let tails = [
        "/".to_string(),
        "/k/pub".to_string(),
        "/k/pub/".to_string(),
        "/k/pub/search".to_string(),
        "/k/pub/search/".to_string(),
        "/k/pub/search?q=zebrafish".to_string(),
        format!("/k/pub/d/{id}"),
        format!("/k/pub/d/{id}/"),
        "/k/other/".to_string(),
        "/nothing".to_string(),
    ];
    for tail in tails {
        let resp = get(&fx, &r(&fx.good, &tail)).await;
        assert!(!resp.body.contains(secret), "{tail}: token in body");
        assert!(!resp.body.contains(&fx.good), "{tail}: token in body");
        assert!(
            !resp.raw_headers().contains(secret),
            "{tail}: token in headers"
        );
        assert!(resp.header("location").is_none(), "{tail}: no redirects");
        assert!(resp.header("set-cookie").is_none(), "{tail}: no cookies");
    }
    let bad = r(&format!("kbr_{}", "D".repeat(43)), "/");
    let resp = get(&fx, &bad).await;
    assert!(!resp.raw_headers().contains("DDDDDDDD") && !resp.body.contains("DDDDDDDD"));
}

#[tokio::test]
async fn every_page_depth_links_to_pages_that_resolve() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Alpha Report").unwrap().clone();
    let t = &fx.good;
    // M3: the same page at both spellings of every route; each link on it,
    // resolved as a browser would, must land on a 200.
    let pages = [
        format!("/r/{t}"),
        format!("/r/{t}/"),
        format!("/r/{t}/k/pub"),
        format!("/r/{t}/k/pub/"),
        format!("/r/{t}/k/pub/?page=2"),
        format!("/r/{t}/k/pub/search"),
        format!("/r/{t}/k/pub/search/"),
        format!("/r/{t}/k/pub/search?q=zebrafish"),
        format!("/r/{t}/k/pub/d/{id}"),
        format!("/r/{t}/k/pub/d/{id}/"),
    ];
    for page in pages {
        let resp = get(&fx, &page).await;
        assert_eq!(resp.status, 200, "{page}: {resp:?}");
        let links = links_in(&resp.body);
        assert!(
            !links.is_empty(),
            "{page}: a page with no links is a dead end"
        );
        for href in links {
            assert!(
                !href.starts_with("http") && !href.starts_with("//") && !href.starts_with('/'),
                "{page}: link `{href}` must be relative"
            );
            let target = resolve(&page, &href);
            let next = get(&fx, &target).await;
            assert_eq!(
                next.status, 200,
                "{page}: `{href}` resolves to {target}: {next:?}"
            );
        }
    }
}

#[tokio::test]
async fn search_never_returns_other_kb_hits() {
    let fx = boot(Opts::default()).await;
    // The same word is in every corpus. Searching `pub` returns pub's docs
    // and nothing from the others, whatever they hold.
    let resp = get(&fx, &r(&fx.good, "/k/pub/search?q=zebrafish")).await;
    assert_eq!(resp.status, 200, "{resp:?}");
    assert!(resp.body.contains("Alpha Report"), "{}", resp.body);
    for foreign in [
        "Other Secret Doc",
        "Memory Secret Doc",
        "Session Secret Doc",
        "CORPUS-MARKER",
    ] {
        assert!(
            !resp.body.contains(foreign),
            "`{foreign}` leaked into pub search: {}",
            resp.body
        );
    }
    // A kb outside the grant cannot be searched at all.
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    assert_eq!(
        get(&fx, &r(&fx.good, "/k/other/search?q=zebrafish")).await,
        missing
    );
    // Over-long and hostile queries are bounded, not reflected raw.
    let long = "a".repeat(5000);
    let big = get(&fx, &r(&fx.good, &format!("/k/pub/search?q={long}"))).await;
    assert_eq!(big.status, 200);
    assert!(big.body.len() < 20_000, "{}", big.body.len());
    let xss = get(
        &fx,
        &r(
            &fx.good,
            "/k/pub/search?q=%22%3E%3Cscript%3Ealert(1)%3C/script%3E",
        ),
    )
    .await;
    assert!(!xss.body.contains("<script"), "{}", xss.body);
}

#[tokio::test]
async fn search_is_not_an_oracle_for_redacted_strings() {
    let fx = boot(Opts::default()).await;
    // `pub` redacts `SECRET-<digits>`; alpha.html contains `SECRET-123`. The
    // plain word still finds alpha, the redacted string must not.
    let ok = get(&fx, &r(&fx.good, "/k/pub/search?q=zebrafish")).await;
    assert!(ok.body.contains("Alpha Report"), "{}", ok.body);
    let probe = get(&fx, &r(&fx.good, "/k/pub/search?q=SECRET-123")).await;
    assert_eq!(probe.status, 200, "{probe:?}");
    assert!(
        !probe.body.contains("Alpha Report"),
        "a hit confirmed a redacted string: {}",
        probe.body
    );
}

#[tokio::test]
async fn security_headers_present() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let ok = [
        get(&fx, &r(&fx.good, "/")).await,
        get(&fx, &r(&fx.good, "/k/pub/")).await,
        get(&fx, &r(&fx.good, "/k/pub/search?q=beta")).await,
        get(&fx, &r(&fx.good, &format!("/k/pub/d/{id}"))).await,
    ];
    let refused = [
        get(&fx, "/r/nope/").await,
        get(&fx, &r(&fx.good, "/k/other/")).await,
        send(fx.addr, "POST", &r(&fx.good, "/"), READER_HOST, &[]).await,
    ];
    for (i, resp) in ok.iter().chain(refused.iter()).enumerate() {
        let csp = resp.header("content-security-policy").unwrap_or("");
        assert!(csp.contains("default-src 'none'"), "#{i}: {resp:?}");
        assert!(csp.contains("style-src 'unsafe-inline'"), "#{i}");
        assert!(csp.contains("img-src data:"), "#{i}");
        assert!(
            csp.contains("base-uri 'none'") && csp.contains("form-action 'self'"),
            "#{i}"
        );
        assert_eq!(
            resp.header("x-content-type-options"),
            Some("nosniff"),
            "#{i}"
        );
        assert_eq!(resp.header("referrer-policy"), Some("no-referrer"), "#{i}");
        assert_eq!(
            resp.header("cache-control"),
            Some("private, no-store"),
            "#{i}"
        );
        assert_eq!(
            resp.header("x-robots-tag"),
            Some("noindex, nofollow"),
            "#{i}"
        );
    }
    for resp in &ok {
        assert!(resp
            .header("content-type")
            .unwrap_or("")
            .starts_with("text/html"));
        assert!(resp.body.contains("noindex"), "robots meta on every page");
        assert!(!resp.body.contains("<script"));
    }
}

#[tokio::test]
async fn rate_limit_429_after_budget() {
    // Per-token budget.
    let fx = boot(Opts {
        rate_per_minute: 5,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let mut statuses = Vec::new();
    for _ in 0..8 {
        statuses.push(get(&fx, &r(&fx.good, "/")).await);
    }
    assert!(
        statuses[..5].iter().all(|s| s.status == 200),
        "{statuses:?}"
    );
    assert!(
        statuses[5..].iter().all(|s| s.status == 429),
        "{statuses:?}"
    );
    assert!(statuses[5].header("retry-after").is_some());
    assert!(statuses[5].body.is_empty());
    assert!(statuses[5].header("content-security-policy").is_some());
    // A different token is unaffected (the budget is per token).
    assert_eq!(get(&fx, &r(&fx.expired, "/")).await.status, 404);

    // Per-client failure budget: three well-shaped wrong tokens, then 429 for
    // another wrong one, but a token that VALIDATES is never refused by it.
    let fx = boot(Opts {
        fail_per_minute: 3,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let bad = format!("kbr_{}", "E".repeat(43));
    for i in 0..3 {
        assert_eq!(get(&fx, &r(&bad, "/")).await.status, 404, "failure {i}");
    }
    let throttled = get(&fx, &r(&bad, "/")).await;
    assert_eq!(throttled.status, 429, "{throttled:?}");
    assert!(throttled.header("retry-after").is_some());
    assert_eq!(
        get(&fx, &r(&fx.good, "/")).await.status,
        200,
        "the owner is not locked out"
    );
}

#[tokio::test]
async fn stray_paths_do_not_spend_the_failure_budget() {
    let fx = boot(Opts {
        fail_per_minute: 2,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    for path in [
        "/favicon.ico",
        "/robots.txt",
        "/apple-touch-icon.png",
        "/r/short/",
        "/r/",
        "/",
    ] {
        for _ in 0..4 {
            assert_eq!(get(&fx, path).await.status, 404, "{path}");
        }
    }
    let _ = send(fx.addr, "POST", "/r/x/", READER_HOST, &[]).await;
    // Still not throttled: a wrong-but-well-shaped token gets a plain 404.
    let bad = format!("kbr_{}", "D".repeat(43));
    assert_eq!(get(&fx, &r(&bad, "/")).await.status, 404);
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn healthz_is_the_uniform_404_on_the_reader_host_only() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let resp = get(&fx, "/healthz").await;
    assert_uniform_404(&resp, "/healthz on the reader Host");
    assert!(!resp.body.contains("uptime") && !resp.body.contains("daemon"));
    let ok = send(fx.addr, "GET", "/healthz", PARENT_HOST, &[]).await;
    assert_eq!(ok.status, 200, "{ok:?}");
    assert!(ok.body.contains("uptime_secs"), "{ok:?}");
}

#[tokio::test]
async fn a_valid_token_with_an_empty_grant_is_a_404_everywhere() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // Issue a live token whose only kb is outside the ceiling.
    let now = chrono::Utc::now().timestamp();
    let (tok, rec) =
        reader_tokens::issue("nothing", vec!["other".into()], now, now + 86_400).unwrap();
    reader_tokens::write_record(&fx.tokens_dir, &rec).unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(
        reader_tokens::RECHECK.as_secs() + 1,
    ))
    .await;
    for tail in ["/", "/k/pub/", "/k/other/", "/k/pub/search?q=a"] {
        assert_uniform_404(&get(&fx, &r(&tok, tail)).await, tail);
    }
}

#[tokio::test]
async fn invalid_reader_config_leaves_the_reader_unmounted_at_boot() {
    // `page_size = 0` is a hard validation error. Validation only gates a
    // RELOAD, so the daemon itself must refuse to mount on first boot: a
    // perfectly valid token gets the same 404 as on an unknown Host.
    let fx = boot(Opts {
        page_size: 0,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let resp = get(&fx, &r(&fx.good, "/")).await;
    assert_eq!(resp.status, 404, "{resp:?}");
    assert!(
        resp.header("content-security-policy").is_none() && resp.header("x-robots-tag").is_none(),
        "the reader answered although its config is invalid: {resp:?}"
    );
    let ok = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    assert_eq!(
        get(&ok, &r(&ok.good, "/")).await.status,
        200,
        "the same fixture with a valid config mounts"
    );
}

#[tokio::test]
async fn two_records_with_one_hash_are_honoured_only_when_both_are_live() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
    let now = chrono::Utc::now().timestamp();
    let (_, mut dup) = reader_tokens::issue("dup", vec!["pub".into()], now, now + 86_400).unwrap();
    dup.sha256 = reader_tokens::hash_token(&fx.good);
    dup.revoked = true;
    dup.revoked_at = Some(now);
    reader_tokens::write_record(&fx.tokens_dir, &dup).unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(
        reader_tokens::RECHECK.as_secs() + 1,
    ))
    .await;
    assert_uniform_404(
        &get(&fx, &r(&fx.good, "/")).await,
        "a revoked twin kills the hash",
    );
}

#[tokio::test]
async fn last_use_is_persisted_and_dead_tokens_are_logged_at_info() {
    let cap = captured_logs();
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
    let file = fx.state_dir.join(reader_tokens::LAST_USED_FILE);
    let mut seen = None;
    for _ in 0..50 {
        let m = reader_tokens::read_last_used(&fx.state_dir);
        if let Some(t) = m.get(&fx.good_id) {
            seen = Some(*t);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let t = seen.unwrap_or_else(|| panic!("no last-use written to {}", file.display()));
    assert!((chrono::Utc::now().timestamp() - t).abs() < 60);
    // An expired and a revoked token still being tried leave an INFO line
    // naming the token id and why, never the token.
    assert_eq!(get(&fx, &r(&fx.expired, "/")).await.status, 404);
    assert_eq!(get(&fx, &r(&fx.revoked, "/")).await.status, 404);
    let logs = String::from_utf8_lossy(&cap.0.lock().unwrap()).into_owned();
    let dead: Vec<&str> = logs.lines().filter(|l| l.contains("dead token")).collect();
    assert!(
        dead.iter()
            .any(|l| l.contains("expired") && l.contains("INFO")),
        "{dead:?}"
    );
    assert!(
        dead.iter()
            .any(|l| l.contains("revoked") && l.contains("INFO")),
        "{dead:?}"
    );
    assert!(!logs.contains(&fx.expired[4..]) && !logs.contains(&fx.revoked[4..]));
}

#[tokio::test]
async fn reading_view_is_sanitised_and_rewritten() {
    let fx = boot(Opts::default()).await;
    let alpha = fx.pub_ids.get("Alpha Report").unwrap().clone();
    let beta = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let resp = get(&fx, &r(&fx.good, &format!("/k/pub/d/{alpha}"))).await;
    assert_eq!(resp.status, 200, "{resp:?}");
    let b = &resp.body;
    for gone in [
        "PROMPT-LEAK-MARKER",
        "LEAK_SCRIPT",
        "LEAK_ONLOAD",
        "LEAK_CLICK",
        "SVG-LEAK-TEXT",
        "evil.example/t.png",
        "<script",
        "onload",
        "onclick",
        "color:red",
        "SECRET-123",
    ] {
        // The one exception is the printed external URL, checked below.
        assert!(!b.contains(gone), "`{gone}` survived: {b}");
    }
    assert!(
        b.contains("[redacted]"),
        "the kb's own redaction rule applies: {b}"
    );
    assert!(
        b.contains("[figure omitted]") && b.contains("[image omitted]"),
        "{b}"
    );
    // External link: text with the URL printed, never an anchor to it.
    assert!(b.contains("external site"), "{b}");
    assert!(b.contains("(https://evil.example/x)"), "{b}");
    assert!(!b.contains("href=\"https://evil.example"), "{b}");
    // Relative link to a sibling: rewritten to the reader's own document URL.
    assert!(b.contains(&format!("k/pub/d/{beta}#r-part")), "{b}");
    // Unresolvable link: text, no href.
    assert!(b.contains("gone link") && !b.contains("gone.html"), "{b}");
    // Fragment kept under the heading-id prefix.
    assert!(
        b.contains("href=\"#r-intro\"") && b.contains("id=\"r-intro\""),
        "{b}"
    );
    // The kb-prompt is gone even though this kb has `strip_kb_prompt = false`.
    // Markdown renders through the same pipeline.
    let gamma = fx.pub_ids.get("Gamma Markdown").unwrap().clone();
    let md = get(&fx, &r(&fx.good, &format!("/k/pub/d/{gamma}"))).await;
    assert_eq!(md.status, 200, "{md:?}");
    assert!(
        md.body.contains("Gamma Markdown") && md.body.contains(&format!("k/pub/d/{beta}")),
        "{}",
        md.body
    );
}

#[tokio::test]
async fn oversize_document_is_a_stub() {
    let fx = boot(Opts::default()).await;
    let big = fx.pub_ids.get("Big Document").unwrap().clone();
    let resp = get(&fx, &r(&fx.good, &format!("/k/pub/d/{big}"))).await;
    assert_eq!(resp.status, 200, "{resp:?}");
    assert!(resp.body.contains("too large"), "{}", resp.body);
    assert!(
        !resp.body.contains("word word word"),
        "the body must not be rendered at all"
    );
}

#[tokio::test]
async fn corpus_list_pages_and_no_filesystem_path_leaks() {
    let fx = boot(Opts::default()).await; // page_size = 2, five docs
    let p1 = get(&fx, &r(&fx.good, "/k/pub/")).await;
    let p2 = get(&fx, &r(&fx.good, "/k/pub/?page=2")).await;
    let p3 = get(&fx, &r(&fx.good, "/k/pub/?page=3")).await;
    let past = get(&fx, &r(&fx.good, "/k/pub/?page=999999")).await;
    assert!(
        p1.body.contains("page 1 of 3")
            && p1.body.contains("Next")
            && !p1.body.contains("Previous"),
        "{}",
        p1.body
    );
    assert!(
        p2.body.contains("Previous") && p2.body.contains("Next"),
        "{}",
        p2.body
    );
    assert!(
        p3.body.contains("Previous") && !p3.body.contains("Next"),
        "{}",
        p3.body
    );
    assert_eq!(past.status, 200);
    let title_count: usize = [&p1, &p2, &p3]
        .iter()
        .map(|p| {
            [
                "Alpha Report",
                "Beta Notes",
                "Gamma Markdown",
                "Delta Nested",
                "Big Document",
            ]
            .iter()
            .filter(|t| p.body.contains(**t))
            .count()
        })
        .sum();
    assert_eq!(title_count, 5, "every document appears on exactly one page");

    // M4: nothing in any response names a filesystem location.
    let id = fx.pub_ids.get("Alpha Report").unwrap().clone();
    let tmp = fx.tmp.path().to_string_lossy().into_owned();
    for tail in [
        "/",
        "/k/pub/",
        "/k/pub/?page=2",
        "/k/pub/search?q=zebrafish",
        &format!("/k/pub/d/{id}"),
    ] {
        let resp = get(&fx, &r(&fx.good, tail)).await;
        for needle in [tmp.as_str(), "/srv/", "pub-src", "source_path", ".html\""] {
            assert!(
                !resp.body.contains(needle),
                "{tail}: `{needle}` in {}",
                resp.body
            );
            assert!(
                !resp.raw_headers().contains(needle),
                "{tail}: `{needle}` in headers"
            );
        }
    }
}

// ------------------------------------------------------- log redaction ----

#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);

struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for CaptureWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = CaptureWriter;
    fn make_writer(&'a self) -> CaptureWriter {
        CaptureWriter(self.0.clone())
    }
}

fn captured_logs() -> &'static Capture {
    static CAP: OnceLock<Capture> = OnceLock::new();
    CAP.get_or_init(|| {
        let cap = Capture(Arc::new(Mutex::new(Vec::new())));
        let sub = tracing_subscriber::fmt()
            .with_writer(cap.clone())
            .with_ansi(false)
            .with_env_filter(tracing_subscriber::EnvFilter::new(
                "warn,kb_server=debug,tower_http=debug",
            ))
            .with_span_events(
                tracing_subscriber::fmt::format::FmtSpan::NEW
                    | tracing_subscriber::fmt::format::FmtSpan::CLOSE,
            )
            .finish();
        tracing::subscriber::set_global_default(sub)
            .expect("no other global subscriber in this binary");
        cap
    })
}

#[tokio::test]
async fn logs_carry_the_token_id_never_the_token() {
    let cap = captured_logs();
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    for tail in ["/", "/k/pub/", "/k/pub/search?q=a"] {
        assert_eq!(get(&fx, &r(&fx.good, tail)).await.status, 200);
    }
    // A bad token typed on the reader Host and on the parent Host.
    let typo = format!("kbr_{}", "F".repeat(43));
    let _ = get(&fx, &r(&typo, "/")).await;
    let _ = send(fx.addr, "GET", &r(&typo, "/"), PARENT_HOST, &[]).await;
    let logs = String::from_utf8_lossy(&cap.0.lock().unwrap()).into_owned();
    let secret = &fx.good[reader_tokens::TOKEN_PREFIX.len()..];
    assert!(
        !logs.contains(secret),
        "the token reached a log line:\n{logs}"
    );
    assert!(
        !logs.contains(&typo[4..]),
        "a mistyped token reached a log line"
    );
    assert!(
        logs.contains("/r/_/"),
        "the span must carry the redacted path:\n{logs}"
    );
    // The audit line: one per authorised request, keyed by the token id.
    let audit: Vec<&str> = logs
        .lines()
        .filter(|l| l.contains("reader request") && l.contains(&fx.good_id))
        .collect();
    assert!(
        audit.len() >= 3,
        "expected an audit line per request, got {audit:?}"
    );
    assert!(audit.iter().all(|l| l.contains("INFO")), "{audit:?}");
}
