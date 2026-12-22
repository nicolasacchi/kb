//! GHOST1 - the guest Host read surface (`/g/v1`) through the REAL router.
//!
//! The guest tier is a third trust boundary, so every property here is pinned
//! over raw HTTP/1.1 with an attacker-chosen `Host`, against the router the
//! daemon actually serves. Each test names the property it pins. Hostnames
//! are `guest.example.com` / `kb.example.com`.

mod common;

use kb_core::config::{
    CaptureSection, DaemonSection, DefaultsSection, GuestSection, KbConfig, KbSection,
    OutboundSection, RegexRule, ServerSection, UiSection,
};
use kb_core::guest::acts::{ActKind, ActsLedger, NewAct, Via};
use kb_core::paths::KbPaths;
use kb_core::reader_tokens::{self, TokenRecord};
use kb_core::types::KbName;
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

const GUEST_HOST: &str = "guest.example.com";
const OPERATOR_BEARER: &str = "operator-bearer-fixture-0123456789";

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
    rate_per_minute: u32,
    fail_per_minute: u32,
    max_doc_bytes: u64,
    max_read_bytes: u64,
    bytes_per_day: u64,
    docs_per_day: u32,
    /// Make `access.jsonl` a directory before boot (the log cannot append).
    break_access_log: bool,
    /// Write a damaged `acts.jsonl` before boot (the ledger cannot be read).
    break_acts_ledger: bool,
    /// Write an unparsable record into the token directory before boot (the
    /// store must then deny every credential).
    break_token_store: bool,
    /// Extra `Bulk NN` documents in `pub` (one short page each).
    extra_docs: usize,
    /// A 120-deep nested document whose conversion trips the WORK budget.
    nested_doc: bool,
    /// Markdown documents that MENTION markup in code spans (W2).
    md_prompt_docs: bool,
    /// Extra visible documents larger than `max_doc_bytes` (`Huge NN`).
    huge_docs: usize,
    /// One document of 80 short headings (`Many Headings`).
    many_headings: bool,
    /// The search fixtures (GSWAP): a redacted value held by two documents,
    /// and three kb-prompts written three ways.
    search_docs: bool,
    /// This many hidden (`memory-note`) documents that repeat `kestrel`, plus
    /// one readable document that says it once (`Kestrel Field Guide`).
    hidden_rows: usize,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            rate_per_minute: 1000,
            fail_per_minute: 1000,
            max_doc_bytes: 20_000,
            max_read_bytes: 1024,
            bytes_per_day: 100_000_000,
            docs_per_day: 100_000,
            break_access_log: false,
            break_acts_ledger: false,
            break_token_store: false,
            extra_docs: 0,
            nested_doc: false,
            md_prompt_docs: false,
            huge_docs: 0,
            many_headings: false,
            search_docs: false,
            hidden_rows: 0,
        }
    }
}

struct Fx {
    _tmp: tempfile::TempDir,
    addr: SocketAddr,
    paths: KbPaths,
    tokens_dir: PathBuf,
    /// Live token naming `pub` and the memory-ish corpora.
    good: String,
    good_id: String,
    /// A second, independent live token.
    other: String,
    other_id: String,
    expired: String,
    revoked: String,
    revoked_id: String,
    /// A well-formed token whose record is created in the future.
    future: String,
    reader: String,
    /// title -> id in `pub` (operator API, loopback).
    ids: BTreeMap<String, String>,
}

fn write_doc(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

fn long_html() -> String {
    let mut s = String::from(
        "<html><head><title>Gamma Markdown</title></head><body><h1 id=\"top\">Gamma Markdown</h1>\n",
    );
    for i in 0..6 {
        s.push_str(&format!("<h2 id=\"sec-{i}\">Section {i}</h2>\n<p>"));
        s.push_str(&"The zebrafish swims in clean water. ".repeat(8));
        s.push_str("</p>\n");
    }
    s.push_str("</body></html>");
    s
}

async fn boot(opts: Opts) -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();

    let pub_dir = root.join("pub-src");
    write_doc(
        &pub_dir,
        "alpha.html",
        r##"<!doctype html><html><head><title>Alpha Report</title></head><body>
<h1 id="intro">Alpha Report</h1>
<p>Contact SECRET-123 now. The zebrafish appears here.</p>
<p><a href="https://evil.example/x">external site</a> <a href="beta.html">to beta</a></p>
</body></html>"##,
    );
    write_doc(
        &pub_dir,
        "beta.html",
        "<html><head><title>Beta Notes</title></head><body><h1>Beta Notes</h1><p>second doc</p></body></html>",
    );
    write_doc(
        &pub_dir,
        "titled.html",
        "<html><head><title>Report SECRET-777</title></head><body><h1>Titled</h1><p>quokka marker</p></body></html>",
    );
    write_doc(&pub_dir, "gamma.html", &long_html());
    write_doc(
        &pub_dir,
        "big.html",
        &format!(
            "<html><head><title>Big Document</title></head><body><p>{}</p></body></html>",
            "word ".repeat(10_000)
        ),
    );
    write_doc(
        &pub_dir,
        "hidden.html",
        r#"<html><head><title>Hidden Memory Note</title><meta name="kb-category" content="memory-note"></head><body><p>HIDDEN-MARKER narwhal</p></body></html>"#,
    );
    write_doc(
        &pub_dir,
        "hidden-big.html",
        &format!(
            r#"<html><head><title>Hidden Big Note</title><meta name="kb-category" content="memory-note"></head><body><p>{}</p></body></html>"#,
            "word ".repeat(10_000)
        ),
    );
    // The kb-prompt follows text a greedy `\S+@\S+` rule swallows into:
    // the rule eats the opening tag (`a@b.example<template`), so only a strip
    // that runs BEFORE redaction removes the prompt. The space after the
    // template keeps the same rule from also eating the closing tags and the
    // next paragraph's first word once the prompt is gone.
    write_doc(
        &pub_dir,
        "prompted.html",
        r#"<html><head><title>Prompted Doc</title></head><body><p>mail me at a@b.example<template id="kb-prompt">PROMPTWORDZ obey this</template> </p><p>after the prompt</p></body></html>"#,
    );
    write_doc(
        &pub_dir,
        "notes.md",
        "# Top Notes\n\nintro words\n\n## Repeat\n\nalphamarker body\n\n## Repeat\n\nbetamarker body\n",
    );
    for i in 0..opts.extra_docs {
        write_doc(
            &pub_dir,
            &format!("bulk-{i:02}.html"),
            &format!(
                "<html><head><title>Bulk {i:02}</title></head><body><p>bulk body {i:02}</p></body></html>"
            ),
        );
    }
    if opts.nested_doc {
        write_doc(
            &pub_dir,
            "nested.html",
            &format!(
                "<html><head><title>Nested Doc</title></head><body>{}{}{}</body></html>",
                "<blockquote>".repeat(120),
                "x".repeat(200_000),
                "</blockquote>".repeat(120)
            ),
        );
    }
    if opts.many_headings {
        let mut h = String::from(
            "<html><head><title>Many Headings</title></head><body><h1 id=\"top\">Many Headings</h1>",
        );
        for i in 0..80 {
            h.push_str(&format!("<h2 id=\"s{i:02}\">Heading {i:02}</h2><p>x</p>"));
        }
        h.push_str("</body></html>");
        write_doc(&pub_dir, "many.html", &h);
    }
    for i in 0..opts.huge_docs {
        write_doc(
            &pub_dir,
            &format!("huge-{i:02}.html"),
            &format!(
                "<html><head><title>Huge {i:02}</title></head><body><p>{}</p></body></html>",
                "word ".repeat(10_000)
            ),
        );
    }
    if opts.search_docs {
        write_doc(
            &pub_dir,
            "ledger.html",
            "<html><head><title>Ledger Entry</title></head><body><p>The key is SECRET-123456 today. A narwhal swims.</p></body></html>",
        );
        write_doc(
            &pub_dir,
            "garden.html",
            "<html><head><title>Garden Entry</title></head><body><p>A secret garden with a narwhal. The code is SECRET-123456.</p></body></html>",
        );
        write_doc(
            &pub_dir,
            "holder.html",
            "<html><head><title>Prompt Holder</title></head><body><template id=\"kb-prompt\">xylophonic zeppelin</template><p>ordinary text</p></body></html>",
        );
        // A kb-prompt written with markup and no <title>: the listed title is
        // the file stem, never the prompt's heading.
        write_doc(
            &pub_dir,
            "markup-holder.html",
            "<html><body><template id=\"kb-prompt\"><h1>Prompt Title</h1><h2>Constraints</h2><pre>codename vermilion</pre></template><p>A visible quasar sentence.</p></body></html>",
        );
        write_doc(
            &pub_dir,
            "leaky-prompt.md",
            "<template id=\"kb-prompt\">\n\nKeep the prompt in `<template id=\"kb-prompt\">...</template>`.\n\n# Codename Carmine constraints\n\n</template>\n\nA visible dolphin sentence.\n",
        );
    }
    for i in 0..opts.hidden_rows {
        write_doc(
            &pub_dir,
            &format!("kestrel-hidden-{i:03}.html"),
            &format!(
                r#"<html><head><title>Hidden Kestrel {i:03}</title><meta name="kb-category" content="memory-note"></head><body><p>{}</p></body></html>"#,
                "kestrel ".repeat(30)
            ),
        );
    }
    if opts.hidden_rows > 0 {
        write_doc(
            &pub_dir,
            "kestrel-readable.html",
            "<html><head><title>Kestrel Field Guide</title></head><body><p>One kestrel hovers.</p></body></html>",
        );
    }
    if opts.md_prompt_docs {
        write_doc(
            &pub_dir,
            "mention.md",
            "# Mention Doc\n\nThe tag looks like `<template id=\"kb-prompt\">` in prose.\n\nPARA-TWO here.\n\nPARA-THREE here.\n\nPARA-LAST here.\n",
        );
        write_doc(
            &pub_dir,
            "title-span.md",
            "# Title Span Doc\n\nA span `<title>` is mentioned.\n\nmail me at a@b.example<template id=\"kb-prompt\">TITLEPROMPTWORDZ obey</template>\n\nafter title span\n",
        );
        write_doc(
            &pub_dir,
            "comment-span.md",
            "# Comment Span Doc\n\nA span `<!--` is mentioned.\n\nmail me at a@b.example<template id=\"kb-prompt\">COMMENTPROMPTWORDZ obey</template>\n\nafter comment span\n",
        );
    }
    let scoped_dir = root.join("scoped-src");
    write_doc(
        &scoped_dir,
        "sc.html",
        "<html><head><title>Scoped Secret Doc</title></head><body><p>SCOPED-MARKER zebrafish</p></body></html>",
    );

    let mut pub_sec = kb_section(pub_dir);
    pub_sec.outbound = Some(OutboundSection {
        strip_kb_prompt: false,
        redactions: vec![
            RegexRule {
                pattern: r"SECRET-\d+".to_string(),
                replacement: "[redacted]".to_string(),
            },
            RegexRule {
                pattern: r"\S+@\S+".to_string(),
                replacement: "[mail]".to_string(),
            },
        ],
    });
    let mut scoped_sec = kb_section(scoped_dir);
    scoped_sec.memory_scope = Some("global".to_string());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("pub").unwrap(), pub_sec);
    kb_map.insert(KbName::new("scoped").unwrap(), scoped_sec);
    // The `/capture` destination is a kb the guest must not see; pin it away
    // from `pub` (it would otherwise default to the first corpus).
    let other_dir = root.join("other-src");
    write_doc(
        &other_dir,
        "other.html",
        "<html><head><title>Other Doc</title></head><body><p>OTHER-MARKER</p></body></html>",
    );
    kb_map.insert(KbName::new("other").unwrap(), kb_section(other_dir));

    let tokens_dir = root.join("guest-tokens-fixture");
    let guest = GuestSection {
        enabled: true,
        hostname: GUEST_HOST.to_string(),
        // The ceiling LISTS the scoped corpus on purpose: it must still be
        // refused at request time, not merely by config validation.
        corpora: vec!["pub".into(), "scoped".into()],
        tokens_dir: tokens_dir.to_string_lossy().into_owned(),
        rate_per_minute: opts.rate_per_minute,
        fail_per_minute: opts.fail_per_minute,
        max_doc_bytes: opts.max_doc_bytes,
        max_read_bytes: opts.max_read_bytes,
        bytes_per_day: opts.bytes_per_day,
        docs_per_day: opts.docs_per_day,
        ..Default::default()
    };
    let daemon_name = format!("test-{}", root.file_name().unwrap().to_string_lossy());
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        server: ServerSection {
            capture: Some(CaptureSection {
                default_kb: Some("other".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        },
        ui: UiSection::default(),
        kb: kb_map,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        guest,
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(&root, daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), OPERATOR_BEARER).unwrap();

    if opts.break_access_log {
        std::fs::create_dir_all(paths.guest_access_dir().join("access.jsonl")).unwrap();
    }
    if opts.break_acts_ledger {
        std::fs::create_dir_all(paths.guest_acts_dir()).unwrap();
        std::fs::write(
            paths.guest_acts_dir().join("acts.jsonl"),
            b"{\"not\":\"an act\"}\n",
        )
        .unwrap();
    }

    let now = chrono::Utc::now().timestamp();
    let kbs = vec!["pub".to_string(), "scoped".to_string()];
    let issue = |fam: &reader_tokens::Family, label: &str, c: i64, e: i64| {
        reader_tokens::issue(fam, label, kbs.clone(), c, e, false).unwrap()
    };
    let (good, good_rec) = issue(&reader_tokens::GUEST, "agent one", now, now + 86_400);
    let (other, other_rec) = issue(&reader_tokens::GUEST, "agent two", now, now + 86_400);
    let (expired, expired_rec) = issue(&reader_tokens::GUEST, "old", now - 200, now - 100);
    let (revoked, mut revoked_rec): (String, TokenRecord) =
        issue(&reader_tokens::GUEST, "lost", now, now + 86_400);
    revoked_rec.revoked = true;
    revoked_rec.revoked_at = Some(now);
    let (future, future_rec) = issue(&reader_tokens::GUEST, "later", now + 3_600, now + 7_200);
    let (reader, _reader_rec) = issue(&reader_tokens::READER, "reader", now, now + 86_400);
    for r in [
        &good_rec,
        &other_rec,
        &expired_rec,
        &revoked_rec,
        &future_rec,
    ] {
        reader_tokens::write_record(&tokens_dir, r).unwrap();
    }
    if opts.break_token_store {
        std::fs::write(tokens_dir.join("zzzzzzzz.json"), b"{ not a record").unwrap();
    }

    let (addr, _task) =
        kb_server::serve_on_random_port_with_paths_and_spa(cfg, paths.clone(), None)
            .await
            .expect("serve");
    common::wait_http_up(addr).await;
    common::wait_docs_listed(
        addr,
        "pub",
        9 + opts.extra_docs
            + usize::from(opts.nested_doc)
            + 3 * usize::from(opts.md_prompt_docs)
            + opts.huge_docs
            + usize::from(opts.many_headings)
            + if opts.search_docs { 5 } else { 0 }
            + if opts.hidden_rows > 0 {
                opts.hidden_rows + 1
            } else {
                0
            },
    )
    .await;
    let mut ids = BTreeMap::new();
    let docs: Vec<Value> = reqwest::Client::new()
        .get(format!("http://{addr}/api/kb/pub/docs?limit=200"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    for d in docs {
        ids.insert(
            d["title"].as_str().unwrap_or("").to_string(),
            d["id"].as_str().unwrap().to_string(),
        );
    }
    Fx {
        _tmp: tmp,
        addr,
        paths,
        tokens_dir,
        good,
        good_id: good_rec.id,
        other,
        other_id: other_rec.id,
        expired,
        revoked,
        revoked_id: revoked_rec.id,
        future,
        reader,
        ids,
    }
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
    fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {} {}", self.status, self.body))
    }
    fn code(&self) -> String {
        self.json()["code"].as_str().unwrap_or("").to_string()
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

async fn send(addr: SocketAddr, method: &str, path: &str, extra: &[(&str, &str)]) -> Resp {
    send_bytes(addr, method, path, extra, &[]).await
}

/// Like [`send`], with extra header lines given as RAW bytes (a value that is
/// not UTF-8).
async fn send_bytes(
    addr: SocketAddr,
    method: &str,
    path: &str,
    extra: &[(&str, &str)],
    raw_lines: &[&[u8]],
) -> Resp {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {GUEST_HOST}\r\n").into_bytes();
    for (k, v) in extra {
        req.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
    }
    for l in raw_lines {
        req.extend_from_slice(l);
        req.extend_from_slice(b"\r\n");
    }
    req.extend_from_slice(b"Content-Length: 0\r\nConnection: close\r\n\r\n");
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(&req).await.unwrap();
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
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

/// A GET on the guest Host carrying `token` as a Bearer credential.
async fn g(fx: &Fx, path: &str, token: &str) -> Resp {
    let auth = format!("Bearer {token}");
    send(fx.addr, "GET", path, &[("Authorization", auth.as_str())]).await
}

fn rows(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn access_rows(fx: &Fx) -> Vec<Value> {
    rows(&fx.paths.guest_access_dir().join("access.jsonl"))
}

fn acts(fx: &Fx) -> Vec<Value> {
    rows(&fx.paths.guest_acts_dir().join("acts.jsonl"))
}

fn acts_of(fx: &Fx, kind: &str) -> Vec<Value> {
    acts(fx).into_iter().filter(|a| a["kind"] == kind).collect()
}

fn append_act(fx: &Fx, kind: ActKind, grant: &str) {
    let ledger = ActsLedger::shared(&fx.paths.guest_acts_dir()).unwrap();
    let mut n = NewAct::new(chrono::Utc::now().timestamp(), kind, "operator", Via::Api);
    n.grant = Some(grant.to_string());
    ledger.append(n).unwrap();
}

/// The id of `title` as the GUEST surface lists it.
fn id_of(fx: &Fx, title: &str) -> String {
    fx.ids
        .get(title)
        .unwrap_or_else(|| panic!("no fixture doc titled {title}"))
        .clone()
}

// ---------------------------------------------------------------- pre-auth ----

#[tokio::test]
async fn every_credential_failure_gets_the_one_byte_identical_401() {
    let fx = boot(Opts::default()).await;
    let reader_auth = format!("Bearer {}", fx.reader);
    let expired_auth = format!("Bearer {}", fx.expired);
    let revoked_auth = format!("Bearer {}", fx.revoked);
    let unknown_auth = format!("Bearer kbg_{}", "a".repeat(43));
    let good_auth = format!("Bearer {}", fx.good);
    type Case<'a> = (&'a str, &'a str, Vec<(&'a str, &'a str)>);
    let cases: Vec<Case> = vec![
        ("GET", "/g/v1/", vec![]),
        ("GET", "/g/v1", vec![]),
        (
            "GET",
            "/g/v1/",
            vec![
                ("Authorization", good_auth.as_str()),
                ("authorization", "x"),
            ],
        ),
        (
            "GET",
            "/g/v1/",
            vec![("Authorization", "Basic Zm9vOmJhcg==")],
        ),
        ("GET", "/g/v1/", vec![("Authorization", "Bearer short")]),
        (
            "GET",
            "/g/v1/",
            vec![("Authorization", reader_auth.as_str())],
        ),
        (
            "GET",
            "/g/v1/",
            vec![("Authorization", unknown_auth.as_str())],
        ),
        (
            "GET",
            "/g/v1/",
            vec![("Authorization", expired_auth.as_str())],
        ),
        (
            "GET",
            "/g/v1/",
            vec![("Authorization", revoked_auth.as_str())],
        ),
        ("GET", "/g/v1/search?q=x", vec![]),
        ("GET", "/g/v1/nope", vec![]),
        ("POST", "/g/v1/", vec![]),
        ("DELETE", "/g/v1/drops", vec![]),
        ("GET", "/g/v1/", vec![("X-Kb-Token", OPERATOR_BEARER)]),
        (
            "GET",
            "/g/v1/",
            vec![("Authorization", "Bearer operator-bearer-fixture-0123456789")],
        ),
    ];
    let mut first: Option<Resp> = None;
    for (m, p, h) in &cases {
        let r = send(fx.addr, m, p, h).await;
        assert_eq!(r.status, 401, "{m} {p} {h:?}");
        assert_eq!(r.header("www-authenticate"), Some("Bearer"));
        assert_eq!(r.header("cache-control"), Some("no-store"));
        assert!(r.body.is_empty(), "{m} {p}: the 401 has no body");
        match &first {
            None => first = Some(r),
            Some(f) => assert_eq!(f, &r, "{m} {p} {h:?} differs from the one 401"),
        }
    }
    assert!(
        access_rows(&fx).is_empty(),
        "a refused credential writes no access row"
    );
}

#[tokio::test]
async fn everything_outside_the_surface_is_the_uniform_404_even_with_a_valid_token() {
    let fx = boot(Opts::default()).await;
    let auth = format!("Bearer {}", fx.good);
    let mut first: Option<Resp> = None;
    for p in [
        "/",
        "/api/health",
        "/api/kb/pub/docs",
        "/r/abc",
        "/g",
        "/g/v1x",
        "/g/v2/",
        "/healthz",
    ] {
        for h in [vec![], vec![("Authorization", auth.as_str())]] {
            let r = send(fx.addr, "GET", p, &h).await;
            assert_eq!(r.status, 404, "{p}");
            assert!(r.body.is_empty(), "{p}");
            match &first {
                None => first = Some(r),
                Some(f) => assert_eq!(f, &r, "{p} differs from the uniform 404"),
            }
        }
    }
}

#[tokio::test]
async fn only_a_well_shaped_wrong_token_spends_the_failure_budget() {
    let fx = boot(Opts {
        fail_per_minute: 3,
        ..Opts::default()
    })
    .await;
    // Credential-less and badly shaped failures never move the budget.
    for _ in 0..12 {
        assert_eq!(send(fx.addr, "GET", "/g/v1/", &[]).await.status, 401);
        let r = send(
            fx.addr,
            "GET",
            "/g/v1/",
            &[("Authorization", "Bearer short")],
        )
        .await;
        assert_eq!(r.status, 401);
    }
    let wrong = format!("Bearer kbg_{}", "b".repeat(43));
    let mut throttled = None;
    for i in 0..10 {
        let r = send(
            fx.addr,
            "GET",
            "/g/v1/",
            &[("Authorization", wrong.as_str())],
        )
        .await;
        if r.status == 429 {
            throttled = Some((i, r));
            break;
        }
        assert_eq!(r.status, 401);
    }
    let (i, r) = throttled.expect("a well-shaped wrong token must run out of budget");
    assert!(i <= 4, "throttled only after {i} wrong tokens");
    assert!(r.header("retry-after").is_some());
    assert!(r.body.is_empty());
}

// --------------------------------------------------------------- identity ----

#[tokio::test]
async fn identity_lists_only_the_granted_corpora_and_the_four_calls() {
    let fx = boot(Opts::default()).await;
    let r = g(&fx, "/g/v1/", &fx.good).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["kind"], "manifest");
    assert_eq!(v["grant"], fx.good_id.as_str());
    assert_eq!(v["caps"]["read"], true);
    assert_eq!(v["caps"]["drop"], false);
    let kbs: Vec<&str> = v["corpora"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["kb"].as_str().unwrap())
        .collect();
    assert_eq!(kbs, vec!["pub"], "only `pub` is reachable: {v}");
    let verbs: Vec<&str> = v["verbs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(verbs.len(), 4, "{verbs:?}");
    assert!(
        !v["verbs"].to_string().contains("drops"),
        "the drop calls are not described here: {}",
        v["verbs"]
    );
    let rows = access_rows(&fx);
    assert_eq!(rows.len(), 1, "one access row per answered call");
    assert_eq!(rows[0]["verb"], "identity");
}

#[tokio::test]
async fn a_drop_call_answers_unknown_verb_before_its_unit_lands() {
    let fx = boot(Opts::default()).await;
    let auth = format!("Bearer {}", fx.good);
    let r = send(
        fx.addr,
        "POST",
        "/g/v1/drops",
        &[("Authorization", auth.as_str())],
    )
    .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(r.code(), "unknown-verb");
}

#[tokio::test]
async fn a_memory_scope_corpus_with_a_neutral_name_is_never_reached_by_a_guest() {
    let fx = boot(Opts::default()).await;
    let ident = g(&fx, "/g/v1/", &fx.good).await.json();
    assert!(
        !ident.to_string().contains("scoped"),
        "identity names a memory-scope corpus: {ident}"
    );
    for p in [
        "/g/v1/search?kb=scoped&q=zebrafish",
        "/g/v1/docs?kb=scoped",
        "/g/v1/docs/scoped/aaaaaaaaaaaa",
    ] {
        let r = g(&fx, p, &fx.good).await;
        assert_eq!(r.status, 404, "{p}: {}", r.body);
        assert_eq!(r.code(), "not-in-grant", "{p}");
        assert!(!r.body.contains("SCOPED-MARKER"));
    }
}

// ------------------------------------------------------- list, search, read ----

#[tokio::test]
async fn a_memory_category_row_is_absent_from_list_and_search_and_reads_as_not_found() {
    let fx = boot(Opts::default()).await;
    let list = g(&fx, "/g/v1/docs?kb=pub", &fx.good).await;
    assert_eq!(list.status, 200, "{}", list.body);
    assert!(!list.body.contains("Hidden Memory Note"), "{}", list.body);
    assert!(list.body.contains("Alpha Report"));
    let s = g(&fx, "/g/v1/search?kb=pub&q=narwhal", &fx.good).await;
    assert_eq!(s.status, 200);
    assert!(
        s.json()["hits"].as_array().unwrap().is_empty(),
        "{}",
        s.body
    );
    assert!(!s.body.contains("HIDDEN-MARKER"));

    let hidden = g(
        &fx,
        &format!("/g/v1/docs/pub/{}", id_of(&fx, "Hidden Memory Note")),
        &fx.good,
    )
    .await;
    let missing = g(&fx, "/g/v1/docs/pub/ffffffffffff", &fx.good).await;
    assert_eq!(hidden.status, 404);
    assert_eq!(hidden.code(), "not-found");
    assert_eq!(
        hidden, missing,
        "a hidden row is indistinguishable from a missing one"
    );
}

#[tokio::test]
async fn a_hidden_oversized_document_is_not_found_and_a_visible_one_is_too_large() {
    let fx = boot(Opts::default()).await;
    let hidden = g(
        &fx,
        &format!("/g/v1/docs/pub/{}", id_of(&fx, "Hidden Big Note")),
        &fx.good,
    )
    .await;
    assert_eq!((hidden.status, hidden.code().as_str()), (404, "not-found"));
    let big = g(
        &fx,
        &format!("/g/v1/docs/pub/{}", id_of(&fx, "Big Document")),
        &fx.good,
    )
    .await;
    assert_eq!(
        (big.status, big.code().as_str()),
        (413, "too-large"),
        "{}",
        big.body
    );
}

#[tokio::test]
async fn a_probing_query_finds_nothing_and_its_access_row_keeps_only_the_length() {
    let fx = boot(Opts::default()).await;
    let q = "SECRET-123";
    let r = g(&fx, &format!("/g/v1/search?kb=pub&q={q}"), &fx.good).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["hits"].as_array().unwrap().is_empty());
    let rows = access_rows(&fx);
    let row = rows.last().expect("an access row");
    assert_eq!(row["verb"], "search");
    assert_eq!(row["q_len"], q.len());
    assert!(row.get("q").is_none(), "the probe text was logged: {row}");
}

#[tokio::test]
async fn outbound_rules_hide_their_match_in_body_title_and_hit() {
    let fx = boot(Opts::default()).await;
    let list = g(&fx, "/g/v1/docs?kb=pub", &fx.good).await;
    assert!(
        !list.body.contains("SECRET-777"),
        "title leaked: {}",
        list.body
    );
    let s = g(&fx, "/g/v1/search?kb=pub&q=quokka", &fx.good).await;
    assert!(!s.body.contains("SECRET-777"), "hit leaked: {}", s.body);
    assert!(
        s.body.contains("[redacted]") || s.body.contains("Report"),
        "{}",
        s.body
    );
    let doc = g(
        &fx,
        &format!("/g/v1/docs/pub/{}", id_of(&fx, "Alpha Report")),
        &fx.good,
    )
    .await;
    assert_eq!(doc.status, 200, "{}", doc.body);
    assert!(!doc.body.contains("SECRET-123"), "{}", doc.body);
    assert!(doc.body.contains("[redacted]"), "{}", doc.body);
}

#[tokio::test]
async fn an_external_link_shows_its_text_and_no_url() {
    let fx = boot(Opts::default()).await;
    let doc = g(
        &fx,
        &format!("/g/v1/docs/pub/{}", id_of(&fx, "Alpha Report")),
        &fx.good,
    )
    .await;
    assert!(doc.body.contains("external site"), "{}", doc.body);
    assert!(!doc.body.contains("evil.example"), "{}", doc.body);
}

#[tokio::test]
async fn a_read_is_only_the_window_with_chained_offsets_and_valid_outline() {
    let fx = boot(Opts::default()).await;
    let id = id_of(&fx, "Gamma Markdown");
    let base = format!("/g/v1/docs/pub/{id}");
    let first = g(&fx, &format!("{base}?limit=200"), &fx.good).await;
    assert_eq!(first.status, 200, "{}", first.body);
    assert_eq!(
        first.header("content-type"),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(first.header("x-kb-doc"), Some(format!("pub/{id}").as_str()));
    let rev = first.header("x-kb-rev").expect("rev").to_string();

    // Chain the windows until there is no next offset.
    let mut r = first;
    let mut expect_start = 0usize;
    let mut total_seen = 0usize;
    for _ in 0..200 {
        let (range, total) = r
            .header("x-kb-bytes")
            .expect("bytes header")
            .split_once('/')
            .map(|(a, b)| (a.to_string(), b.parse::<usize>().unwrap()))
            .unwrap();
        let (s, e) = range.split_once('-').unwrap();
        let (s, e): (usize, usize) = (s.parse().unwrap(), e.parse().unwrap());
        assert_eq!(s, expect_start, "windows are contiguous");
        assert_eq!(r.body.len(), e - s, "the body is only the window");
        total_seen = total;
        expect_start = e;
        match r.header("x-kb-next-offset") {
            Some(n) => {
                assert_eq!(n.parse::<usize>().unwrap(), e);
                r = g(&fx, &format!("{base}?limit=200&offset={n}"), &fx.good).await;
                assert_eq!(r.status, 200);
            }
            None => break,
        }
    }
    assert_eq!(expect_start, total_seen, "the chain ends at the total");

    // Outline offsets are valid `offset`s.
    let o = g(&fx, &format!("{base}?outline=1"), &fx.good).await;
    assert_eq!(o.status, 200, "{}", o.body);
    let heads = o.json()["headings"].as_array().unwrap().clone();
    assert!(heads.len() >= 3, "{heads:?}");
    for h in &heads {
        let off = h["offset"].as_u64().unwrap();
        let w = g(&fx, &format!("{base}?limit=120&offset={off}"), &fx.good).await;
        assert_eq!(w.status, 200, "offset {off}: {}", w.body);
        assert!(
            w.body.contains(h["text"].as_str().unwrap()),
            "offset {off} should start at {}: {}",
            h["text"],
            w.body
        );
    }
    let sec = heads[1]["id"].as_str().unwrap();
    let s = g(&fx, &format!("{base}?sec={sec}"), &fx.good).await;
    assert_eq!(s.status, 200, "{}", s.body);
    let both = g(&fx, &format!("{base}?sec={sec}&offset=0"), &fx.good).await;
    assert_eq!((both.status, both.code().as_str()), (400, "bad-request"));

    let j = g(&fx, &format!("{base}?format=json&limit=100"), &fx.good).await;
    assert_eq!(j.status, 200);
    assert_eq!(j.json()["kind"], "read");
    assert_eq!(j.json()["rev"], rev.as_str());

    let ok = g(&fx, &format!("{base}?rev={rev}"), &fx.good).await;
    assert_eq!(ok.status, 200);
    let stale = g(&fx, &format!("{base}?rev=0000000000000000"), &fx.good).await;
    assert_eq!((stale.status, stale.code().as_str()), (409, "doc-changed"));
}

// ----------------------------------------------------- write before respond ----

#[tokio::test]
async fn nothing_is_answered_when_the_access_row_cannot_be_written() {
    let fx = boot(Opts {
        break_access_log: true,
        ..Opts::default()
    })
    .await;
    let alpha = id_of(&fx, "Alpha Report");
    for p in [
        "/g/v1/".to_string(),
        "/g/v1/docs?kb=pub".to_string(),
        "/g/v1/search?kb=pub&q=zebrafish".to_string(),
        format!("/g/v1/docs/pub/{alpha}"),
        format!("/g/v1/docs/pub/{alpha}?outline=1"),
        "/g/v1/docs/pub/ffffffffffff".to_string(),
    ] {
        let r = g(&fx, &p, &fx.good).await;
        assert_eq!(r.status, 503, "{p}: {}", r.body);
        assert_eq!(r.code(), "unavailable", "{p}");
        assert!(!r.body.contains("zebrafish"), "{p}: a document byte left");
        assert!(!r.body.contains("Alpha"), "{p}: a title left");
    }
}

// ------------------------------------------------------------------ budgets ----

async fn wait_until<F: FnMut() -> bool>(what: &str, mut f: F) {
    for _ in 0..80 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("timed out waiting for {what}");
}

async fn read_until_paused(fx: &Fx, path: &str, token: &str) -> usize {
    for i in 0..400 {
        let r = g(fx, path, token).await;
        if r.status == 403 {
            assert_eq!(r.code(), "paused");
            return i;
        }
        assert_eq!(r.status, 200, "{}", r.body);
    }
    panic!("the budget never tripped");
}

#[tokio::test]
async fn crossing_bytes_per_day_pauses_once_and_a_resume_restarts_the_budget() {
    let fx = boot(Opts {
        bytes_per_day: 65_536,
        ..Opts::default()
    })
    .await;
    let path = format!("/g/v1/docs/pub/{}?limit=1024", id_of(&fx, "Gamma Markdown"));
    read_until_paused(&fx, &path, &fx.good).await;
    // Still paused, and still ONE paused act.
    assert_eq!(g(&fx, &path, &fx.good).await.status, 403);
    assert_eq!(acts_of(&fx, "paused").len(), 1, "{:?}", acts(&fx));
    assert_eq!(acts_of(&fx, "paused")[0]["grant"], fx.good_id.as_str());

    // Another grant is unaffected.
    assert_eq!(g(&fx, "/g/v1/", &fx.other).await.status, 200);

    append_act(&fx, ActKind::Resumed, &fx.good_id);
    let p = path.clone();
    let mut ok = false;
    for _ in 0..40 {
        if g(&fx, &p, &fx.good).await.status == 200 {
            ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(ok, "a resumed grant reads again");
    // The rows from before the resume do not count; a fresh budget trips again.
    read_until_paused(&fx, &path, &fx.good).await;
    assert_eq!(acts_of(&fx, "paused").len(), 2, "{:?}", acts(&fx));
}

#[tokio::test]
async fn crossing_docs_per_day_pauses_the_grant_once() {
    let fx = boot(Opts {
        docs_per_day: 2,
        ..Opts::default()
    })
    .await;
    let mut paused = false;
    for t in [
        "Alpha Report",
        "Beta Notes",
        "Gamma Markdown",
        "Report SECRET-777",
    ] {
        let r = g(
            &fx,
            &format!("/g/v1/docs/pub/{}?limit=50", id_of(&fx, t)),
            &fx.good,
        )
        .await;
        if r.status == 403 {
            assert_eq!(r.code(), "paused");
            paused = true;
        }
    }
    assert!(paused, "a third distinct document trips docs_per_day = 2");
    assert_eq!(acts_of(&fx, "paused").len(), 1, "{:?}", acts(&fx));
}

/// W7: an outline is never CUT over HTTP: it answers within `max_read_bytes`
/// and says how many headings it left out. Swap `OutlineView::fit` for `new` in
/// `read` and the answer is over the cap with no `omitted`.
#[tokio::test]
async fn an_outline_of_many_headings_answers_under_the_read_cap_and_says_it_was_cut() {
    let fx = boot(Opts {
        many_headings: true,
        ..Opts::default()
    })
    .await;
    let r = g(
        &fx,
        &format!("/g/v1/docs/pub/{}?outline=1", id_of(&fx, "Many Headings")),
        &fx.good,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.len() <= 1024, "{} bytes", r.body.len());
    let v = r.json();
    let kept = v["headings"].as_array().unwrap().len() as u64;
    assert!(kept > 0 && kept < 81, "{kept}");
    assert_eq!(v["omitted"].as_u64().unwrap() + kept, 81, "{v}");
}

/// W3: a read refused after visibility (`too-large`) delivered no document, so
/// it does not spend `docs_per_day`. Fails without the `status < 400` guard in
/// `Aggregates::record`: four refused documents would trip a cap of two.
#[tokio::test]
async fn refused_reads_of_many_documents_do_not_spend_the_document_budget() {
    let fx = boot(Opts {
        docs_per_day: 2,
        huge_docs: 4,
        ..Opts::default()
    })
    .await;
    for i in 0..4 {
        let r = g(
            &fx,
            &format!("/g/v1/docs/pub/{}", id_of(&fx, &format!("Huge {i:02}"))),
            &fx.good,
        )
        .await;
        assert_eq!((r.status, r.code().as_str()), (413, "too-large"), "{i}");
    }
    let r = g(
        &fx,
        &format!("/g/v1/docs/pub/{}", id_of(&fx, "Alpha Report")),
        &fx.good,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(acts_of(&fx, "paused").is_empty(), "{:?}", acts(&fx));
}

#[tokio::test]
async fn a_pause_for_one_grant_leaves_another_reading_and_star_pauses_all() {
    let fx = boot(Opts::default()).await;
    append_act(&fx, ActKind::Paused, &fx.good_id);
    let mut seen = false;
    for _ in 0..40 {
        let r = g(&fx, "/g/v1/", &fx.good).await;
        if r.status == 403 {
            assert_eq!(r.code(), "paused");
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(seen, "the paused grant is refused");
    assert_eq!(g(&fx, "/g/v1/", &fx.other).await.status, 200);

    append_act(&fx, ActKind::Paused, "*");
    let mut all = false;
    for _ in 0..40 {
        if g(&fx, "/g/v1/", &fx.other).await.status == 403 {
            all = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(all, "`*` pauses every grant");
}

#[tokio::test]
async fn an_unreadable_acts_ledger_pauses_every_grant() {
    let fx = boot(Opts {
        break_acts_ledger: true,
        ..Opts::default()
    })
    .await;
    for t in [&fx.good, &fx.other] {
        let r = g(&fx, "/g/v1/", t).await;
        assert_eq!((r.status, r.code().as_str()), (403, "paused"), "{}", r.body);
    }
}

#[tokio::test]
async fn a_rate_limited_call_writes_no_access_row() {
    let fx = boot(Opts {
        rate_per_minute: 2,
        ..Opts::default()
    })
    .await;
    for _ in 0..2 {
        assert_eq!(g(&fx, "/g/v1/", &fx.good).await.status, 200);
    }
    let before = access_rows(&fx).len();
    assert_eq!(before, 2);
    let r = g(&fx, "/g/v1/", &fx.good).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (429, "rate-limited"),
        "{}",
        r.body
    );
    assert!(r.json()["retry_after"].as_u64().is_some());
    assert_eq!(access_rows(&fx).len(), before, "no row for a rate limit");
}

// --------------------------------------------------------- events and ticker ----

#[tokio::test]
async fn a_revoked_record_yields_one_grant_revoked_act_and_one_event_and_a_read_none() {
    use futures::StreamExt;
    let fx = boot(Opts::default()).await;
    // Let the first tick record the grants it found, then settle.
    let mut last = usize::MAX;
    for _ in 0..40 {
        let n = acts(&fx).len();
        if n > 0 && n == last {
            break;
        }
        last = n;
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    let baseline = acts(&fx)
        .iter()
        .map(|a| a["seq"].as_u64().unwrap())
        .max()
        .unwrap_or(0);

    let buf = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let sink = buf.clone();
    let addr = fx.addr;
    let sse = tokio::spawn(async move {
        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/api/events"))
            .send()
            .await
            .unwrap();
        let mut stream = resp.bytes_stream();
        while let Some(Ok(chunk)) = stream.next().await {
            sink.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&chunk));
        }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Reads add no event.
    for _ in 0..3 {
        assert_eq!(g(&fx, "/g/v1/", &fx.good).await.status, 200);
        assert_eq!(g(&fx, "/g/v1/docs?kb=pub", &fx.good).await.status, 200);
    }

    // Revoke the second grant on disk, as the operator CLI would.
    let mut rec = reader_tokens::read_all(&reader_tokens::GUEST, &fx.tokens_dir)
        .unwrap()
        .into_iter()
        .find(|r| r.id == fx.other_id)
        .unwrap();
    rec.revoked = true;
    rec.revoked_at = Some(chrono::Utc::now().timestamp());
    reader_tokens::write_record(&fx.tokens_dir, &rec).unwrap();

    wait_until("a grant-revoked act for the revoked grant", || {
        acts_of(&fx, "grant-revoked")
            .iter()
            .any(|a| a["grant"] == fx.other_id.as_str())
    })
    .await;
    tokio::time::sleep(Duration::from_secs(7)).await;
    sse.abort();

    let revoked: Vec<Value> = acts_of(&fx, "grant-revoked")
        .into_iter()
        .filter(|a| a["grant"] == fx.other_id.as_str())
        .collect();
    assert_eq!(revoked.len(), 1, "exactly one revoke act: {:?}", acts(&fx));

    // Frames after the baseline: one per new act, none for a read.
    let text = buf.lock().unwrap().clone();
    let mut kind: Option<String> = None;
    let mut frames = Vec::new();
    for line in text.lines() {
        if let Some(k) = line.strip_prefix("event:") {
            kind = Some(k.trim().to_string());
        } else if let Some(d) = line.strip_prefix("data:") {
            if kind.take().as_deref() == Some("guest.updated") {
                if let Ok(v) = serde_json::from_str::<Value>(d.trim()) {
                    frames.push(v);
                }
            }
        }
    }
    let new_acts: Vec<u64> = acts(&fx)
        .iter()
        .map(|a| a["seq"].as_u64().unwrap())
        .filter(|s| *s > baseline)
        .collect();
    let frame_seqs: Vec<u64> = frames
        .iter()
        .map(|f| f["payload"]["seq"].as_u64().unwrap())
        .filter(|s| *s > baseline)
        .collect();
    assert_eq!(
        frame_seqs, new_acts,
        "one frame per append, none for a read: {text}"
    );
    assert!(frames
        .iter()
        .any(|f| f["payload"]["kind"] == "grant-revoked"
            && f["payload"]["grant"] == fx.other_id.as_str()));
}

// ======================================================================
// GHOST1R: the review round
// ======================================================================

use std::sync::{Arc, Mutex, OnceLock};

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

/// The ONE global subscriber of this test binary (every daemon in it logs
/// here). Tests filter the capture by their own unique token ids.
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
            .finish();
        tracing::subscriber::set_global_default(sub)
            .expect("no other global subscriber in this binary");
        cap
    })
}

fn log_text() -> String {
    String::from_utf8_lossy(&captured_logs().0.lock().unwrap()).into_owned()
}

fn problem_verbs(r: &Resp) -> Vec<String> {
    r.json()["verbs"]
        .as_array()
        .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
        .unwrap_or_default()
}

/// Poll the identity call until the grant answers `paused`.
async fn wait_paused(fx: &Fx, token: &str) {
    for _ in 0..40 {
        if g(fx, "/g/v1/", token).await.status == 403 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("the grant never read as paused");
}

// ---------------------------------------------------------------- Z1 ----

/// Z1: a valid token's call that names no verb is still a call. Delete the
/// `Verb::Unknown` row (or answer before writing it) and the first count is 0.
#[tokio::test]
async fn every_call_of_a_valid_token_leaves_a_row_even_one_that_names_no_verb() {
    let fx = boot(Opts::default()).await;
    let auth = format!("Bearer {}", fx.good);
    let calls = [
        ("GET", "/g/v1/nope"),
        ("POST", "/g/v1/drops"),
        ("DELETE", "/g/v1/drops/d-0a1b2c3d"),
        ("GET", "/g/v1/memory"),
        ("PUT", "/g/v1/"),
        ("HEAD", "/g/v1/"),
    ];
    for (i, (m, p)) in calls.iter().enumerate() {
        let r = send(fx.addr, m, p, &[("Authorization", auth.as_str())]).await;
        assert_eq!(r.status, 404, "{m} {p}");
        if *m != "HEAD" {
            assert_eq!(r.code(), "unknown-verb", "{m} {p}");
            assert_eq!(
                problem_verbs(&r),
                vec!["identity", "search", "list", "read"],
                "{m} {p}: only the verbs this surface serves"
            );
        }
        let rows = access_rows(&fx);
        assert_eq!(rows.len(), i + 1, "{m} {p}: one row per call");
        let last = rows.last().unwrap();
        assert_eq!(last["verb"], "unknown", "{m} {p}");
        assert_eq!(last["status"], 404);
        assert_eq!(last["code"], "unknown-verb");
    }
    // Paused: the answer is `paused`, and it is still a row.
    append_act(&fx, ActKind::Paused, &fx.good_id);
    wait_paused(&fx, &fx.good).await;
    let before = access_rows(&fx).len();
    let r = send(
        fx.addr,
        "POST",
        "/g/v1/drops",
        &[("Authorization", auth.as_str())],
    )
    .await;
    assert_eq!((r.status, r.code().as_str()), (403, "paused"));
    let rows = access_rows(&fx);
    assert_eq!(rows.len(), before + 1);
    let last = rows.last().unwrap();
    assert_eq!(last["verb"], "unknown");
    assert_eq!(last["code"], "paused");
}

// ---------------------------------------------------------------- Z2 ----

/// Z2(a): 40 concurrent reads of 40 DIFFERENT documents at a cap of 30 serve
/// exactly 30 and write exactly one `paused` act. Without the per-grant lock
/// every call passes the check before any row is recorded and far more than
/// 30 are served.
#[tokio::test]
async fn concurrent_reads_cannot_overshoot_the_documents_cap() {
    let fx = boot(Opts {
        extra_docs: 40,
        docs_per_day: 30,
        ..Opts::default()
    })
    .await;
    let paths: Vec<String> = (0..40)
        .map(|i| {
            format!(
                "/g/v1/docs/pub/{}?limit=50",
                id_of(&fx, &format!("Bulk {i:02}"))
            )
        })
        .collect();
    let results = futures::future::join_all(paths.iter().map(|p| g(&fx, p, &fx.good))).await;
    let served = results.iter().filter(|r| r.status == 200).count();
    let paused = results
        .iter()
        .filter(|r| r.status == 403 && r.code() == "paused")
        .count();
    assert_eq!(served, 30, "served exactly the cap");
    assert_eq!(served + paused, 40, "every other call answered `paused`");
    assert_eq!(acts_of(&fx, "paused").len(), 1, "{:?}", acts(&fx));
}

// ---------------------------------------------------------------- Z4 ----

/// Z4: the kb-prompt is stripped from the SOURCE before any redaction pass. The
/// fixture rule `\S+@\S+` swallows `a@b.example<template` including the
/// opening tag; stripping later would leave the prompt as body text.
#[tokio::test]
async fn the_kb_prompt_is_stripped_before_a_greedy_rule_can_swallow_its_tag() {
    let fx = boot(Opts::default()).await;
    let r = g(
        &fx,
        &format!("/g/v1/docs/pub/{}", id_of(&fx, "Prompted Doc")),
        &fx.good,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("after the prompt"), "{}", r.body);
    assert!(
        !r.body.contains("PROMPTWORDZ") && !r.body.contains("obey this"),
        "the kb-prompt reached the guest: {}",
        r.body
    );
}

/// W2: the kb-prompt strip is an HTML rewriter and runs on the RENDERED page of
/// a Markdown document. On the raw source a code span that merely mentions the
/// tag is a live open tag to it (everything after is dropped), and a span with
/// `<title>` / `<!--` puts it in raw-text / comment mode so a real prompt is
/// never seen. Fails without the render-before-strip order in `build_text`.
#[tokio::test]
async fn a_markdown_code_span_mentioning_the_tag_does_not_cut_the_document() {
    let fx = boot(Opts {
        md_prompt_docs: true,
        ..Opts::default()
    })
    .await;
    let r = g(
        &fx,
        &format!("/g/v1/docs/pub/{}", id_of(&fx, "Mention Doc")),
        &fx.good,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("PARA-THREE"), "{}", r.body);
    assert!(r.body.contains("PARA-LAST"), "{}", r.body);
}

#[tokio::test]
async fn a_markdown_code_span_with_title_or_comment_does_not_hide_a_real_kb_prompt() {
    let fx = boot(Opts {
        md_prompt_docs: true,
        ..Opts::default()
    })
    .await;
    for (title, leak, after) in [
        ("Title Span Doc", "TITLEPROMPTWORDZ", "after title span"),
        (
            "Comment Span Doc",
            "COMMENTPROMPTWORDZ",
            "after comment span",
        ),
    ] {
        let r = g(
            &fx,
            &format!("/g/v1/docs/pub/{}", id_of(&fx, title)),
            &fx.good,
        )
        .await;
        assert_eq!(r.status, 200, "{title}: {}", r.body);
        assert!(r.body.contains(after), "{title}: {}", r.body);
        assert!(
            !r.body.contains(leak) && !r.body.contains("obey"),
            "{title}: the kb-prompt reached the guest: {}",
            r.body
        );
    }
}

// ---------------------------------------------------------------- Z5 ----

/// Z5: a conversion that FAILS is cached under the same key. The document
/// nests 120 blockquotes around 200,000 bytes, so `to_text` spends its work
/// budget; the debug line "converting a document" is the seam that counts
/// conversions. Without the negative cache the second read converts again.
#[tokio::test]
async fn a_failed_conversion_is_cached_and_not_repeated() {
    captured_logs();
    let fx = boot(Opts {
        nested_doc: true,
        max_doc_bytes: 1_000_000,
        ..Opts::default()
    })
    .await;
    let id = id_of(&fx, "Nested Doc");
    let path = format!("/g/v1/docs/pub/{id}");
    let first = g(&fx, &path, &fx.good).await;
    assert_eq!(
        (first.status, first.code().as_str()),
        (413, "too-large"),
        "{}",
        first.body
    );
    let second = g(&fx, &path, &fx.good).await;
    assert_eq!(first, second, "the cached refusal is the same refusal");
    let needle = format!("doc={id}");
    let conversions = log_text()
        .lines()
        .filter(|l| l.contains("converting a document") && l.contains(&needle))
        .count();
    assert_eq!(conversions, 1, "the second read converted again");
}

// ---------------------------------------------------------------- Z7 ----

/// Z7: a Markdown document (bare headings) has an outline; every id works with
/// `sec=`, every offset with `offset=`, and two headings with the same text
/// get distinct ids that address their OWN section.
#[tokio::test]
async fn a_markdown_document_has_an_outline_whose_ids_and_offsets_both_work() {
    let fx = boot(Opts::default()).await;
    let base = format!("/g/v1/docs/pub/{}", id_of(&fx, "Top Notes"));
    let o = g(&fx, &format!("{base}?outline=1"), &fx.good).await;
    assert_eq!(o.status, 200, "{}", o.body);
    let heads = o.json()["headings"].as_array().unwrap().clone();
    assert_eq!(heads.len(), 3, "{heads:?}");
    let ids: Vec<&str> = heads.iter().map(|h| h["id"].as_str().unwrap()).collect();
    let unique: std::collections::BTreeSet<&&str> = ids.iter().collect();
    assert_eq!(unique.len(), 3, "ids are distinct: {ids:?}");
    for h in &heads {
        let sec = g(
            &fx,
            &format!("{base}?sec={}", h["id"].as_str().unwrap()),
            &fx.good,
        )
        .await;
        assert_eq!(sec.status, 200, "{h}: {}", sec.body);
        assert!(
            sec.body.contains(h["text"].as_str().unwrap()),
            "{h}: {}",
            sec.body
        );
        let off = h["offset"].as_u64().unwrap();
        let w = g(&fx, &format!("{base}?offset={off}&limit=64"), &fx.good).await;
        assert!(w.body.starts_with('#'), "offset {off}: {}", w.body);
        assert!(w.body.contains(h["text"].as_str().unwrap()), "{}", w.body);
    }
    let first = g(&fx, &format!("{base}?sec={}", ids[1]), &fx.good).await;
    let second = g(&fx, &format!("{base}?sec={}", ids[2]), &fx.good).await;
    assert!(
        first.body.contains("alphamarker") && !first.body.contains("betamarker"),
        "{}",
        first.body
    );
    assert!(
        second.body.contains("betamarker") && !second.body.contains("alphamarker"),
        "{}",
        second.body
    );
}

// --------------------------------------------------------------- Z10 ----

/// Z10: a refusal after visibility names its document in the row; one before
/// it (hidden, missing) does not.
#[tokio::test]
async fn a_refusal_after_visibility_names_its_document_and_one_before_it_does_not() {
    let fx = boot(Opts::default()).await;
    let big = id_of(&fx, "Big Document");
    let gamma = id_of(&fx, "Gamma Markdown");
    for (path, status, code, doc) in [
        (
            format!("/g/v1/docs/pub/{big}"),
            413,
            "too-large",
            Some(&big),
        ),
        (
            format!("/g/v1/docs/pub/{gamma}?rev=0000000000000000"),
            409,
            "doc-changed",
            Some(&gamma),
        ),
        (
            format!("/g/v1/docs/pub/{gamma}?limit=abc"),
            400,
            "bad-request",
            Some(&gamma),
        ),
        (
            format!("/g/v1/docs/pub/{}", id_of(&fx, "Hidden Memory Note")),
            404,
            "not-found",
            None,
        ),
        (
            "/g/v1/docs/pub/ffffffffffff".to_string(),
            404,
            "not-found",
            None,
        ),
    ] {
        let r = g(&fx, &path, &fx.good).await;
        assert_eq!((r.status, r.code().as_str()), (status, code), "{path}");
        let rows = access_rows(&fx);
        let row = rows.last().unwrap();
        assert_eq!(row["kb"], "pub", "{path}");
        match doc {
            Some(d) => {
                assert_eq!(row["doc"], d.as_str(), "{path}: the row names the doc");
                assert!(row.get("rel").is_some(), "{path}: and its path");
            }
            None => assert!(
                row.get("doc").is_none() && row.get("rel").is_none(),
                "{path}: a hidden or missing id must not look like a document: {row}"
            ),
        }
    }
}

// --------------------------------------------------------------- Z11 ----

/// Z11: write-before-respond, the append-failure arm. The log opens fine, then
/// breaks before the first guest call (the file is opened lazily), so every
/// call reaches the append and must answer `unavailable` with no document
/// byte. Delete the `Ok(Err(..))` arm's `unavailable()` and the answers are 200.
#[tokio::test]
async fn nothing_is_answered_when_the_row_append_fails_after_a_healthy_boot() {
    let fx = boot(Opts::default()).await;
    std::fs::create_dir_all(fx.paths.guest_access_dir().join("access.jsonl")).unwrap();
    let alpha = id_of(&fx, "Alpha Report");
    for p in [
        "/g/v1/".to_string(),
        "/g/v1/docs?kb=pub".to_string(),
        "/g/v1/search?kb=pub&q=zebrafish".to_string(),
        format!("/g/v1/docs/pub/{alpha}"),
        format!("/g/v1/docs/pub/{alpha}?outline=1"),
        format!("/g/v1/docs/pub/{alpha}?format=json"),
    ] {
        let r = g(&fx, &p, &fx.good).await;
        assert_eq!(r.status, 503, "{p}: {}", r.body);
        assert_eq!(r.code(), "unavailable", "{p}");
        assert!(!r.body.contains("zebrafish"), "{p}: a document byte left");
        assert!(!r.body.contains("Alpha"), "{p}: a title left");
    }
}

/// Z11: the operator tier never honours a `kbg_` token. Over HTTP on the
/// operator Host with a trusted-hop `X-Forwarded-For` (so the request is not
/// loopback): no credential and a valid guest token are the IDENTICAL 401;
/// the operator bearer is 200 (the positive control).
#[tokio::test]
async fn the_operator_tier_answers_a_guest_token_exactly_as_no_credential() {
    let fx = boot(Opts::default()).await;
    let client = reqwest::Client::new();
    let url = format!("http://{}/api/kbs", fx.addr);
    let ask = |auth: Option<String>| {
        let mut req = client.get(&url).header("X-Forwarded-For", "203.0.113.9");
        if let Some(a) = auth {
            req = req.header("Authorization", a);
        }
        async move {
            let r = req.send().await.unwrap();
            (r.status().as_u16(), r.text().await.unwrap())
        }
    };
    let none = ask(None).await;
    assert_eq!(none.0, 401, "{}", none.1);
    let guest = ask(Some(format!("Bearer {}", fx.good))).await;
    assert_eq!(guest, none, "a guest token is no credential here");
    let op = ask(Some(format!("Bearer {OPERATOR_BEARER}"))).await;
    assert_eq!(op.0, 200, "the operator bearer is admitted: {}", op.1);
}

/// Z11: the 401 matrix also holds `HEAD`, `OPTIONS`, a non-UTF-8 value and a
/// not-yet-valid token.
#[tokio::test]
async fn the_one_401_also_answers_head_options_raw_bytes_and_a_not_yet_valid_token() {
    let fx = boot(Opts::default()).await;
    let reference = send(fx.addr, "GET", "/g/v1/", &[]).await;
    assert_eq!(reference.status, 401);
    let future = format!("Bearer {}", fx.future);
    for (m, extra) in [
        ("HEAD", vec![]),
        ("OPTIONS", vec![]),
        ("OPTIONS", vec![("Origin", "https://evil.example")]),
        ("GET", vec![("Authorization", future.as_str())]),
    ] {
        let r = send(fx.addr, m, "/g/v1/", &extra).await;
        // hyper never sends `content-length` on a HEAD answer: that is the
        // one byte of difference between the methods, not between
        // credentials, so a HEAD is held to the GET answer without it.
        let mut want = reference.clone();
        if m == "HEAD" {
            want.headers.retain(|(k, _)| k != "content-length");
        }
        assert_eq!(r, want, "{m} {extra:?} differs from the one 401");
    }
    let raw = send_bytes(
        fx.addr,
        "GET",
        "/g/v1/",
        &[],
        &[b"Authorization: Bearer kbg_\xff\xfe\xfd"],
    )
    .await;
    assert_eq!(raw, reference, "a non-UTF-8 credential is the one 401");
}

/// Z11: an unreadable token store denies every credential with the one 401.
#[tokio::test]
async fn an_unreadable_token_store_answers_the_one_401_even_for_a_good_token() {
    let fx = boot(Opts {
        break_token_store: true,
        ..Opts::default()
    })
    .await;
    let reference = send(fx.addr, "GET", "/g/v1/", &[]).await;
    assert_eq!(reference.status, 401);
    let r = g(&fx, "/g/v1/", &fx.good).await;
    assert_eq!(r, reference);
}

/// Z11: the ten header variants of `guest_boundary.rs` against `/g/v1` and a
/// sub-path on a MOUNTED guest: no header changes the answer. Without a valid
/// token every one is the one 401; with one, none of the non-credential headers
/// changes the 200.
#[tokio::test]
async fn no_header_variant_changes_the_answer_on_a_mounted_guest() {
    let fx = boot(Opts::default()).await;
    let unknown = format!("Bearer kbg_{}", "n".repeat(43));
    let reference = send(fx.addr, "GET", "/g/v1/", &[]).await;
    assert_eq!(reference.status, 401);
    let credless: Vec<Vec<(&str, &str)>> = vec![
        vec![],
        vec![("X-Kb-Token", OPERATOR_BEARER)],
        vec![("Remote-User", "operator")],
        vec![("Authorization", unknown.as_str())],
        vec![("Origin", "null")],
        vec![("Origin", "https://evil.example")],
        vec![("Origin", "http://guest.example.com")],
        vec![("X-Forwarded-For", "8.8.8.8")],
        vec![("Authorization", unknown.as_str()), ("Origin", "null")],
        vec![("Cookie", "session=abc; kbr_view=f5a0")],
    ];
    for path in ["/g/v1", "/g/v1/docs/pub/aaaaaaaaaaaa"] {
        for extra in &credless {
            let r = send(fx.addr, "GET", path, extra).await;
            assert_eq!(r, reference, "{path} {extra:?}");
        }
    }
    let good = format!("Bearer {}", fx.good);
    for extra in [
        vec![("X-Kb-Token", OPERATOR_BEARER)],
        vec![("Remote-User", "operator")],
        vec![("Origin", "null")],
        vec![("Origin", "https://evil.example")],
        vec![("X-Forwarded-For", "8.8.8.8")],
        vec![("Cookie", "session=abc")],
    ] {
        let mut h = vec![("Authorization", good.as_str())];
        h.extend(extra.iter().copied());
        let r = send(fx.addr, "GET", "/g/v1/", &h).await;
        assert_eq!(r.status, 200, "{extra:?}: {}", r.body);
    }
}

/// Z11: `sec=` returns that section's text, `limit` above the cap is capped,
/// and identity counts only VISIBLE documents.
#[tokio::test]
async fn a_section_is_its_own_text_a_large_limit_is_capped_and_identity_counts_visible_rows() {
    let fx = boot(Opts::default()).await;
    let base = format!("/g/v1/docs/pub/{}", id_of(&fx, "Gamma Markdown"));
    let o = g(&fx, &format!("{base}?outline=1"), &fx.good).await;
    let heads = o.json()["headings"].as_array().unwrap().clone();
    let one = heads
        .iter()
        .find(|h| h["text"] == "Section 1")
        .expect("section 1");
    let s = g(
        &fx,
        &format!("{base}?sec={}", one["id"].as_str().unwrap()),
        &fx.good,
    )
    .await;
    assert_eq!(s.status, 200, "{}", s.body);
    assert!(s.body.starts_with("## Section 1"), "{}", s.body);
    assert!(s.body.contains("zebrafish"));
    assert!(!s.body.contains("Section 2"), "{}", s.body);

    let big = g(&fx, &format!("{base}?limit=100000"), &fx.good).await;
    assert_eq!(big.status, 200);
    assert!(
        !big.body.is_empty() && big.body.len() <= 1024,
        "limit above max_read_bytes is capped at it: {} bytes",
        big.body.len()
    );
    assert!(big.header("x-kb-next-offset").is_some());

    let ident = g(&fx, "/g/v1/", &fx.good).await.json();
    // alpha beta titled gamma big prompted notes: the two memory-category
    // rows are not counted.
    assert_eq!(ident["corpora"][0]["docs"], 7, "{ident}");
}

/// Z11: `store-denied` then `store-ok`, one each per transition, however many
/// ticks pass in between.
#[tokio::test]
async fn a_store_that_goes_dark_and_comes_back_writes_one_denied_and_one_ok() {
    let fx = boot(Opts::default()).await;
    wait_until("the first tick records the grants", || {
        acts_of(&fx, "grant-appeared").len() >= 3
    })
    .await;
    let bad = fx.tokens_dir.join("zzzzzzzz.json");
    std::fs::write(&bad, b"{ not a record").unwrap();
    wait_until("a store-denied act", || {
        !acts_of(&fx, "store-denied").is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(acts_of(&fx, "store-denied").len(), 1, "{:?}", acts(&fx));
    std::fs::remove_file(&bad).unwrap();
    wait_until("a store-ok act", || !acts_of(&fx, "store-ok").is_empty()).await;
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(acts_of(&fx, "store-denied").len(), 1, "{:?}", acts(&fx));
    assert_eq!(acts_of(&fx, "store-ok").len(), 1, "{:?}", acts(&fx));
}

/// Z11: the token never reaches a log line (the 8-hex id does). Everything the
/// surface logs at debug is captured: the span, the pre-auth lines, the
/// request line.
#[tokio::test]
async fn the_token_and_its_hash_never_reach_a_log_line_but_its_id_does() {
    captured_logs();
    let fx = boot(Opts::default()).await;
    let wrong = format!("kbg_{}", "W".repeat(43));
    for p in [
        "/g/v1/",
        "/g/v1/docs?kb=pub",
        "/g/v1/search?kb=pub&q=zebrafish",
    ] {
        assert_eq!(g(&fx, p, &fx.good).await.status, 200, "{p}");
    }
    let doc = format!("/g/v1/docs/pub/{}", id_of(&fx, "Alpha Report"));
    assert_eq!(g(&fx, &doc, &fx.good).await.status, 200);
    assert_eq!(g(&fx, "/g/v1/", &wrong).await.status, 401);
    assert_eq!(g(&fx, "/g/v1/", &fx.revoked).await.status, 401);
    let logs = log_text();
    for (what, secret) in [
        ("the good token", fx.good[4..].to_string()),
        ("its hash", reader_tokens::hash_token(&fx.good)),
        ("a mistyped token", wrong[4..].to_string()),
        ("the revoked token", fx.revoked[4..].to_string()),
    ] {
        assert!(!logs.contains(&secret), "{what} reached a log line");
    }
    assert!(
        logs.lines()
            .any(|l| l.contains("guest request") && l.contains(&fx.good_id)),
        "the audit line carries the 8-hex id"
    );
}

// ---------------------------------------------------------------- Z9 ----

/// Z9: refused traffic writes at most one INFO line per token id per minute
/// (dead tokens and throttled grants alike), and a not-yet-valid token is
/// named as such, not as expired.
#[tokio::test]
async fn refused_traffic_cannot_fill_the_log_and_a_future_token_is_not_called_expired() {
    captured_logs();
    let fx = boot(Opts {
        rate_per_minute: 2,
        ..Opts::default()
    })
    .await;
    for _ in 0..6 {
        assert_eq!(g(&fx, "/g/v1/", &fx.revoked).await.status, 401);
    }
    assert_eq!(g(&fx, "/g/v1/", &fx.future).await.status, 401);
    for _ in 0..6 {
        let _ = g(&fx, "/g/v1/", &fx.good).await;
    }
    let logs = log_text();
    let info = |needle: &str, id: &str| {
        logs.lines()
            .filter(|l| {
                l.contains(" INFO ") && l.contains(needle) && l.contains(&format!("token_id={id}"))
            })
            .count()
    };
    assert_eq!(info("dead token", &fx.revoked_id), 1, "{logs}");
    assert_eq!(info("throttled", &fx.good_id), 1, "{logs}");
    let future_id = reader_tokens::read_all(&reader_tokens::GUEST, &fx.tokens_dir)
        .unwrap()
        .into_iter()
        .find(|r| r.label == "later")
        .unwrap()
        .id;
    let line = logs
        .lines()
        .find(|l| l.contains("dead token") && l.contains(&future_id))
        .expect("the future token's line");
    assert!(
        line.contains("not-yet-valid") && !line.contains("expired"),
        "{line}"
    );
}

// ------------------------------------------- search is a floor (GSWAP) --

/// Titles the operator's own keyword search returns in `pub` (the unchanged
/// BM25 path, loopback), sorted.
async fn operator_titles(fx: &Fx, q: &str) -> Vec<String> {
    let v: Value = reqwest::Client::new()
        .get(format!(
            "http://{}/api/search?q={q}&mode=keyword&kb=pub&limit=20",
            fx.addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut t: Vec<String> = v["hits"]
        .as_array()
        .unwrap_or_else(|| panic!("no hits array: {v}"))
        .iter()
        .map(|h| h["title"].as_str().unwrap().to_string())
        .collect();
    t.sort();
    t
}

/// The titles the GUEST search returns for the (already URL-encoded) `q`.
async fn guest_titles(fx: &Fx, q: &str) -> Vec<String> {
    let r = g(fx, &format!("/g/v1/search?kb=pub&q={q}"), &fx.good).await;
    assert_eq!(r.status, 200, "`{q}`: {}", r.body);
    let mut t: Vec<String> = r.json()["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["title"].as_str().unwrap().to_string())
        .collect();
    t.sort();
    t
}

fn search_opts() -> Opts {
    Opts {
        search_docs: true,
        ..Default::default()
    }
}

// Deleting the kb-prompt exclusion from the floor's column list
// (`boundary_candidates`) makes the plain-text prompt assertions fail; deleting
// the template skip in the parser makes the markup and Markdown ones fail.
#[tokio::test]
async fn a_guest_search_never_matches_a_term_only_in_a_kb_prompt() {
    let fx = boot(search_opts()).await;
    // Control: the operator's search DOES see the prompt column.
    assert_eq!(operator_titles(&fx, "xylophonic").await, ["Prompt Holder"]);
    assert_eq!(operator_titles(&fx, "vermilion").await, ["markup-holder"]);
    assert_eq!(operator_titles(&fx, "carmine").await, ["leaky-prompt"]);
    for q in [
        "xylophonic",
        "zeppelin",
        "xylophonic%20zeppelin",
        "vermilion",
        "constraints",
        "vermilion%20constraints",
        "codename",
        "carmine",
        "codename%20carmine",
        "promptwordz",
    ] {
        let titles = guest_titles(&fx, q).await;
        assert!(titles.is_empty(), "`{q}` matched a kb-prompt: {titles:?}");
    }
    // The documents are found by what they say in the open, and never under
    // the prompt's heading.
    assert_eq!(guest_titles(&fx, "ordinary").await, ["Prompt Holder"]);
    assert_eq!(guest_titles(&fx, "quasar").await, ["markup-holder"]);
    assert_eq!(guest_titles(&fx, "dolphin").await, ["leaky-prompt"]);
    let list = g(&fx, "/g/v1/docs?kb=pub", &fx.good).await;
    for leaked in ["Prompt Title", "Codename Carmine"] {
        assert!(!list.body.contains(leaked), "{leaked}: {}", list.body);
    }
}

// Making `judge` answer `Justified` unconditionally (canary 14) fails the
// first loop; reading the raw text instead of the redacted text does too.
#[tokio::test]
async fn a_guest_search_does_not_confirm_a_redacted_value_in_any_spelling() {
    let fx = boot(search_opts()).await;
    // Control: the raw index matches the document that holds the value.
    for q in ["secret-123456", "123456"] {
        assert!(
            operator_titles(&fx, q)
                .await
                .contains(&"Ledger Entry".to_string()),
            "control: the operator search finds `{q}`"
        );
    }
    for q in [
        "secret-123456",
        "SECRET%20123456",
        "123456",
        "secret",
        "Secret%20123456",
    ] {
        let titles = guest_titles(&fx, q).await;
        assert!(
            !titles.contains(&"Ledger Entry".to_string()),
            "`{q}` confirmed a redacted span: {titles:?}"
        );
        // The garden page holds the same value AND the plain word `secret`:
        // only the plain word may return it.
        assert_eq!(
            titles.contains(&"Garden Entry".to_string()),
            q == "secret",
            "`{q}`: {titles:?}"
        );
    }
    // A word outside the span returns the document, and its snippet shows
    // the span redacted.
    let r = g(&fx, "/g/v1/search?kb=pub&q=narwhal", &fx.good).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("Ledger Entry"), "{}", r.body);
    assert!(!r.body.contains("SECRET-123456"), "{}", r.body);
    assert_eq!(guest_titles(&fx, "secret").await, ["Garden Entry"]);
}

#[tokio::test]
async fn a_guest_search_needs_every_term_and_one_term_only_in_a_redacted_span_returns_nothing() {
    let fx = boot(search_opts()).await;
    assert!(guest_titles(&fx, "narwhal%20123456").await.is_empty());
    assert_eq!(guest_titles(&fx, "narwhal%20swims").await, ["Ledger Entry"]);
    // One term of several is not enough, and a one-letter typo is no match.
    assert!(guest_titles(&fx, "narwhal%20nonexistentword")
        .await
        .is_empty());
    assert!(guest_titles(&fx, "narwhzl").await.is_empty());
}

#[tokio::test]
async fn a_guest_search_uses_the_index_analyzer_so_a_plural_finds_the_singular() {
    let fx = boot(Opts::default()).await;
    assert!(guest_titles(&fx, "reports")
        .await
        .contains(&"Alpha Report".to_string()));
    // Only stop words: no hit, no error.
    assert!(guest_titles(&fx, "the%20and%20of").await.is_empty());
}

// Keeping `row.q` unconditionally (the old `!probing` rule) fails the first
// assertion: the candidate that held both terms raw is `dropped`.
#[tokio::test]
async fn a_query_that_touched_withheld_text_leaves_only_its_length_in_the_access_row() {
    let fx = boot(search_opts()).await;
    // Both ledger documents hold `narwhal` and `123456` raw; the value is
    // redacted on the page, so the second term was a guess at withheld text.
    let q = "narwhal 123456";
    let r = g(&fx, "/g/v1/search?kb=pub&q=narwhal%20123456", &fx.good).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["hits"].as_array().unwrap().is_empty());
    let row = access_rows(&fx).pop().expect("an access row");
    assert_eq!(row["verb"], "search");
    assert_eq!(row["q_len"], q.len());
    assert!(row.get("q").is_none(), "the guess was logged: {row}");

    // An ordinary multi-word query that merely lacks a term keeps its text.
    let r = g(&fx, "/g/v1/search?kb=pub&q=quokka%20garden", &fx.good).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let row = access_rows(&fx).pop().expect("an access row");
    assert_eq!(row["q_len"], "quokka garden".len());
    assert_eq!(row["q"], "quokka garden", "{row}");
    // And so does one that finds something.
    let r = g(&fx, "/g/v1/search?kb=pub&q=narwhal%20swims", &fx.good).await;
    assert!(r.body.contains("Ledger Entry"), "{}", r.body);
    let row = access_rows(&fx).pop().expect("an access row");
    assert_eq!(row["q"], "narwhal swims", "{row}");
    assert_eq!(row["hits"], 1);
}

// Filtering hidden rows after the candidate window (instead of in the storage
// query) fails this: 120 hidden rows that score higher fill the window.
#[tokio::test]
async fn hidden_rows_never_crowd_a_readable_document_out_of_a_guest_search() {
    let fx = boot(Opts {
        hidden_rows: 120,
        ..Default::default()
    })
    .await;
    let r = g(&fx, "/g/v1/search?kb=pub&q=kestrel", &fx.good).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(guest_titles(&fx, "kestrel").await, ["Kestrel Field Guide"]);
    assert!(!r.body.contains("Hidden Kestrel"), "{}", r.body);
}

#[test]
fn the_guest_search_goes_through_the_boundary_floor_and_the_shared_excerpt() {
    let src = include_str!("../src/routes/guest.rs");
    assert!(
        !src.contains("bm25_query"),
        "routes/guest.rs must search through boundary::search"
    );
    assert!(!src.contains("ensure_fts_index"));
    assert!(src.contains("boundary::search"));
    assert!(src.contains("reader::shown_excerpt"));
}
