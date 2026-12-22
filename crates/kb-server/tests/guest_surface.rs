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
    let scoped_dir = root.join("scoped-src");
    write_doc(
        &scoped_dir,
        "sc.html",
        "<html><head><title>Scoped Secret Doc</title></head><body><p>SCOPED-MARKER zebrafish</p></body></html>",
    );

    let mut pub_sec = kb_section(pub_dir);
    pub_sec.outbound = Some(OutboundSection {
        strip_kb_prompt: false,
        redactions: vec![RegexRule {
            pattern: r"SECRET-\d+".to_string(),
            replacement: "[redacted]".to_string(),
        }],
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
    let (reader, _reader_rec) = issue(&reader_tokens::READER, "reader", now, now + 86_400);
    for r in [&good_rec, &other_rec, &expired_rec, &revoked_rec] {
        reader_tokens::write_record(&tokens_dir, r).unwrap();
    }

    let (addr, _task) =
        kb_server::serve_on_random_port_with_paths_and_spa(cfg, paths.clone(), None)
            .await
            .expect("serve");
    common::wait_http_up(addr).await;
    common::wait_docs_listed(addr, "pub", 7).await;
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {GUEST_HOST}\r\n");
    for (k, v) in extra {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("Content-Length: 0\r\nConnection: close\r\n\r\n");
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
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
