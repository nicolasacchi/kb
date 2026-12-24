//! GAPI1 - the operator's view of the guest tier (`/api/guest*`) through the
//! REAL router. `[terminal]` is OFF in every test of this file: the guest gate
//! is its own, so a guest-only deploy must be able to pass it.
//!
//! Each test names the property it pins. Hostnames are `guest.example.com` /
//! `reader.example.com`.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, GuestSection, IdentitySection, KbConfig, KbSection,
    ReaderSection, ServerSection, TerminalFilesSection, TerminalSection, UiSection,
};
use kb_core::guest::access::{AccessLog, NewAccess, Verb};
use kb_core::paths::KbPaths;
use kb_core::reader_tokens::{self, TokenRecord};
use kb_core::types::KbName;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

const GUEST_HOST: &str = "guest.example.com";
const READER_HOST: &str = "reader.example.com";
const OPERATOR_BEARER: &str = "operator-bearer-fixture-0123456789";
const SEED_ROWS: u64 = 30;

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
    enabled: bool,
    /// `false`: an empty hostname, so `[guest]` is enabled but unmounted.
    hostname_ok: bool,
    refuse_token_callers: bool,
    docs_per_day: u32,
    break_access_log: bool,
    break_acts_ledger: bool,
    break_token_store: bool,
    /// Write `SEED_ROWS` access rows (rotating) before boot.
    seed_access: bool,
    reader: bool,
    /// Per-token calls per minute on the guest Host.
    rate_per_minute: u32,
    /// Persist a last-use time of this many days ago for the first grant,
    /// before boot (older than the 24 h the aggregate is rebuilt from).
    last_used_days_ago: Option<i64>,
    /// Grants issued beyond the four named ones.
    extra_grants: usize,
    /// GAPI2: drops on, the two named grants may drop, and extra corpora exist
    /// to promote into (`notes`, `notes2`) or to be refused (`memory-x`,
    /// `uploads` = the terminal files corpus, `htmlonly` = no Markdown
    /// pipeline). The guest ceiling gains `notes`; with `reader` the reader's
    /// gains `notes2`.
    drops: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            enabled: true,
            hostname_ok: true,
            refuse_token_callers: true,
            docs_per_day: 100_000,
            break_access_log: false,
            break_acts_ledger: false,
            break_token_store: false,
            seed_access: false,
            reader: false,
            rate_per_minute: 1000,
            last_used_days_ago: None,
            extra_grants: 0,
            drops: false,
        }
    }
}

struct Fx {
    _tmp: tempfile::TempDir,
    addr: SocketAddr,
    paths: KbPaths,
    tokens_dir: PathBuf,
    good: String,
    good_id: String,
    other: String,
    other_id: String,
    expired_id: String,
    revoked_id: String,
    expired_tok: String,
    revoked_tok: String,
    /// A well-formed token no record carries.
    unknown_tok: String,
    extra_ids: Vec<String>,
    /// The first grant's record (to revoke it later).
    good_rec: TokenRecord,
    /// Source roots of the promote targets (GAPI2).
    notes_dir: PathBuf,
    notes2_dir: PathBuf,
    /// title -> id in `pub`.
    ids: BTreeMap<String, String>,
}

fn write_doc(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

/// Request headers of one case: name, value.
type Headers = Vec<(&'static str, String)>;

/// The i-th seeded access row. Mirrored by the assertions, so a filter test
/// computes its expectation from the same function that wrote the rows.
fn seed_row(i: u64, good: &str, other: &str, at0: i64) -> NewAccess {
    let grant = if i.is_multiple_of(2) { good } else { other };
    let verb = match i % 3 {
        0 => Verb::Read,
        1 => Verb::Search,
        _ => Verb::List,
    };
    let status = if i.is_multiple_of(5) { 404 } else { 200 };
    let mut r = NewAccess::new(at0 + i as i64, grant, verb, status, "203.0.113.0/24");
    r.kb = Some(if i.is_multiple_of(4) { "pub" } else { "scoped" }.to_string());
    if verb == Verb::Read {
        r.doc = Some(format!("doc{}", i % 7));
    }
    if verb == Verb::Search {
        r.q = Some(format!("seeded query {i}"));
    }
    r.bytes_out = 100 + i;
    r
}

async fn boot(opts: Opts) -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();

    let pub_dir = root.join("pub-src");
    write_doc(
        &pub_dir,
        "alpha.html",
        "<html><head><title>Alpha Report</title></head><body><h1>Alpha Report</h1><p>The zebrafish appears here.</p></body></html>",
    );
    write_doc(
        &pub_dir,
        "beta.html",
        "<html><head><title>Beta Notes</title></head><body><h1>Beta Notes</h1><p>second doc</p></body></html>",
    );
    write_doc(
        &pub_dir,
        "gamma.html",
        "<html><head><title>Gamma Doc</title></head><body><h1>Gamma Doc</h1><p>third doc</p></body></html>",
    );
    let scoped_dir = root.join("scoped-src");
    write_doc(
        &scoped_dir,
        "sc.html",
        "<html><head><title>Scoped Doc</title></head><body><p>SCOPED</p></body></html>",
    );
    let other_dir = root.join("other-src");
    write_doc(
        &other_dir,
        "other.html",
        "<html><head><title>Other Doc</title></head><body><p>OTHER</p></body></html>",
    );

    let mut scoped_sec = kb_section(scoped_dir);
    scoped_sec.memory_scope = Some("global".to_string());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("pub").unwrap(), kb_section(pub_dir));
    kb_map.insert(KbName::new("scoped").unwrap(), scoped_sec);
    kb_map.insert(KbName::new("other").unwrap(), kb_section(other_dir));
    let notes_dir = root.join("notes-src");
    let notes2_dir = root.join("notes2-src");
    if opts.drops {
        let mut html_only = kb_section(root.join("htmlonly-src"));
        html_only.indexable_extensions =
            Some(BTreeMap::from([("html".to_string(), "html".to_string())]));
        for (name, sec) in [
            ("notes", kb_section(notes_dir.clone())),
            ("notes2", kb_section(notes2_dir.clone())),
            ("memory-x", kb_section(root.join("memory-x-src"))),
            ("uploads", kb_section(root.join("uploads-src"))),
            ("htmlonly", html_only),
        ] {
            std::fs::create_dir_all(&sec.path).unwrap();
            kb_map.insert(KbName::new(name).unwrap(), sec);
        }
    }

    let tokens_dir = root.join("guest-tokens-fixture");
    let guest = GuestSection {
        enabled: opts.enabled,
        hostname: if opts.hostname_ok {
            GUEST_HOST.to_string()
        } else {
            String::new()
        },
        // The ceiling LISTS the memory-scope corpus on purpose: the board must
        // show it as blocked, and no grant may reach it.
        corpora: if opts.drops {
            vec!["pub".into(), "scoped".into(), "notes".into()]
        } else {
            vec!["pub".into(), "scoped".into()]
        },
        drops: opts.drops,
        tokens_dir: tokens_dir.to_string_lossy().into_owned(),
        rate_per_minute: opts.rate_per_minute,
        fail_per_minute: 1000,
        docs_per_day: opts.docs_per_day,
        refuse_token_callers: opts.refuse_token_callers,
        ..Default::default()
    };
    let reader = if opts.reader {
        ReaderSection {
            enabled: true,
            hostname: READER_HOST.to_string(),
            corpora: if opts.drops {
                vec!["pub".into(), "notes2".into()]
            } else {
                vec!["pub".into()]
            },
            ..Default::default()
        }
    } else {
        ReaderSection::default()
    };
    let daemon_name = format!("test-{}", root.file_name().unwrap().to_string_lossy());
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        server: ServerSection::default(),
        ui: UiSection::default(),
        kb: kb_map,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        guest,
        reader,
        terminal: if opts.drops {
            TerminalSection {
                files: Some(TerminalFilesSection {
                    kb: Some("uploads".to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            }
        } else {
            TerminalSection::default()
        },
        // A name no fixture constant spells, so an act's `by` can only be the
        // caller's identity.
        identity: IdentitySection {
            operator: "carol".to_string(),
            ..Default::default()
        },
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
    let mut kbs = vec!["pub".to_string(), "scoped".to_string()];
    if opts.drops {
        kbs.push("notes".to_string());
        kbs.push("notes2".to_string());
    }
    let issue = |label: &str, c: i64, e: i64| {
        reader_tokens::issue(&reader_tokens::GUEST, label, kbs.clone(), c, e, false).unwrap()
    };
    let issue_drop = |label: &str, c: i64, e: i64| {
        reader_tokens::issue(&reader_tokens::GUEST, label, kbs.clone(), c, e, opts.drops).unwrap()
    };
    let (good, good_rec) = issue_drop("agent one", now, now + 86_400);
    let (other, other_rec) = issue_drop("agent two", now, now + 86_400);
    let (expired_tok, expired_rec) = issue("old", now - 200, now - 100);
    let (revoked_tok, mut revoked_rec): (String, TokenRecord) = issue("lost", now, now + 86_400);
    let (unknown_tok, _) = issue("never stored", now, now + 86_400);
    let mut extra_ids = Vec::new();
    let mut extra_recs = Vec::new();
    for i in 0..opts.extra_grants {
        let (_, rec) = issue(&format!("extra {i}"), now, now + 86_400);
        extra_ids.push(rec.id.clone());
        extra_recs.push(rec);
    }
    revoked_rec.revoked = true;
    revoked_rec.revoked_at = Some(now);
    if opts.enabled {
        for r in [&good_rec, &other_rec, &expired_rec, &revoked_rec] {
            reader_tokens::write_record(&tokens_dir, r).unwrap();
        }
        for r in &extra_recs {
            reader_tokens::write_record(&tokens_dir, r).unwrap();
        }
        if let Some(days) = opts.last_used_days_ago {
            let mut m = BTreeMap::new();
            m.insert(good_rec.id.clone(), now - days * 86_400);
            reader_tokens::write_last_used(&reader_tokens::GUEST, &paths.state, &m).unwrap();
        }
        if opts.break_token_store {
            std::fs::write(tokens_dir.join("zzzzzzzz.json"), b"{ not a record").unwrap();
        }
    }
    if opts.seed_access {
        // A tiny rotation size makes the seeded log span many generations; the
        // handle is dropped before the daemon opens the same directory.
        let log = AccessLog::open(&paths.guest_access_dir(), 700, 16).unwrap();
        for i in 1..=SEED_ROWS {
            log.append(seed_row(i, &good_rec.id, &other_rec.id, now - 40))
                .unwrap();
        }
    }

    let (addr, _task) =
        kb_server::serve_on_random_port_with_paths_and_spa(cfg, paths.clone(), None)
            .await
            .expect("serve");
    common::wait_http_up(addr).await;
    common::wait_docs_listed(addr, "pub", 3).await;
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
        good_rec: good_rec.clone(),
        notes_dir,
        notes2_dir,
        good_id: good_rec.id,
        other,
        other_id: other_rec.id,
        expired_id: expired_rec.id,
        revoked_id: revoked_rec.id,
        expired_tok,
        revoked_tok,
        unknown_tok,
        extra_ids,
        ids,
    }
}

// ------------------------------------------------------------------- http ----

/// An operator-side answer.
struct R {
    status: u16,
    headers: reqwest::header::HeaderMap,
    body: String,
}

impl R {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {} {}", self.status, self.body))
    }
}

/// A request to the operator API (`127.0.0.1:port` Host, loopback peer).
async fn op(fx: &Fx, method: &str, path: &str, headers: &[(&str, String)], body: &str) -> R {
    let c = reqwest::Client::new();
    let url = format!("http://{}{path}", fx.addr);
    let mut rb = match method {
        "GET" => c.get(url),
        "POST" => c.post(url).body(body.to_string()),
        _ => panic!("method"),
    };
    for (k, v) in headers {
        rb = rb.header(*k, v);
    }
    let resp = rb.send().await.unwrap();
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    R {
        status,
        headers,
        body: resp.text().await.unwrap_or_default(),
    }
}

/// The SPA shape: an exact same-host Origin and the guest intent.
fn spa(fx: &Fx) -> Vec<(&'static str, String)> {
    vec![
        ("Origin", format!("http://{}", fx.addr)),
        ("X-Kb-Intent", "guest".to_string()),
    ]
}

fn legacy() -> (&'static str, String) {
    ("Authorization", format!("Bearer {OPERATOR_BEARER}"))
}

async fn overview(fx: &Fx) -> Value {
    let r = op(fx, "GET", "/api/guest", &[], "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

fn grant_of<'a>(ov: &'a Value, id: &str) -> &'a Value {
    ov["grants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == id)
        .unwrap_or_else(|| panic!("no grant {id} in {ov}"))
}

async fn pause(fx: &Fx, grant: Option<&str>) -> R {
    let body = match grant {
        Some(g) => format!("{{\"grant\":\"{g}\"}}"),
        None => "{\"grant\":null}".to_string(),
    };
    op(fx, "POST", "/api/guest/pause", &[], &body).await
}

async fn resume(fx: &Fx, grant: Option<&str>) -> R {
    let body = match grant {
        Some(g) => format!("{{\"grant\":\"{g}\"}}"),
        None => "{\"grant\":null}".to_string(),
    };
    op(fx, "POST", "/api/guest/resume", &spa(fx), &body).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Raw {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Raw {
    fn code(&self) -> String {
        serde_json::from_str::<Value>(&self.body)
            .ok()
            .and_then(|v| v["code"].as_str().map(str::to_string))
            .unwrap_or_default()
    }
}

/// A raw HTTP/1.1 GET with an attacker-chosen Host.
async fn raw_get(addr: SocketAddr, host: &str, path: &str, auth: Option<&str>) -> Raw {
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n");
    if let Some(a) = auth {
        req.push_str(&format!("Authorization: Bearer {a}\r\n"));
    }
    req.push_str("Connection: close\r\n\r\n");
    raw_send(addr, &req).await
}

/// The SPA's own call with a 3 MiB body. The server may answer and close
/// before it has read all of it, which a normal client reports as a send
/// error: here the write may fail and the answer is still read.
async fn raw_big(fx: &Fx, method: &str, path: &str) -> Raw {
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {}\r\n", fx.addr);
    for (k, v) in spa(fx) {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    let big = "x".repeat(3 * 1024 * 1024);
    req.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n{big}",
        big.len()
    ));
    raw_send(fx.addr, &req).await
}

async fn raw_send(addr: SocketAddr, req: &str) -> Raw {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let _ = s.write_all(req.as_bytes()).await;
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf).await;
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(buf.len());
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let body_raw = if split + 4 <= buf.len() {
        buf[split + 4..].to_vec()
    } else {
        Vec::new()
    };
    let mut lines = head.lines();
    let status = lines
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
    let body = if chunked {
        // a single-chunk body is all these tests read
        let text = String::from_utf8_lossy(&body_raw).into_owned();
        text.split("\r\n").nth(1).unwrap_or("").to_string()
    } else {
        String::from_utf8_lossy(&body_raw).into_owned()
    };
    Raw {
        status,
        headers,
        body,
    }
}

async fn g(fx: &Fx, path: &str, token: &str) -> Raw {
    raw_get(fx.addr, GUEST_HOST, path, Some(token)).await
}

fn file_rows(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn acts(fx: &Fx) -> Vec<Value> {
    file_rows(&fx.paths.guest_acts_dir().join("acts.jsonl"))
}

fn acts_of(fx: &Fx, kind: &str) -> Vec<Value> {
    acts(fx).into_iter().filter(|a| a["kind"] == kind).collect()
}

fn id_of(fx: &Fx, title: &str) -> String {
    fx.ids
        .get(title)
        .unwrap_or_else(|| panic!("no fixture doc titled {title}"))
        .clone()
}

// ------------------------------------------------------------------- off ----

#[tokio::test]
async fn guest_off_makes_every_route_a_bodiless_404_and_creates_nothing_on_disk() {
    let fx = boot(Opts {
        enabled: false,
        ..Opts::default()
    })
    .await;
    let mut calls: Vec<(&str, &str, Headers)> = vec![
        ("GET", "/api/guest", vec![]),
        ("GET", "/api/guest/log", vec![]),
        ("GET", "/api/guest/log?kind=acts", spa(&fx)),
        ("POST", "/api/guest/pause", vec![]),
        ("POST", "/api/guest/resume", vec![]),
        ("POST", "/api/guest/resume", spa(&fx)),
    ];
    calls.push(("POST", "/api/guest/pause", spa(&fx)));
    for (m, p, h) in &calls {
        let r = op(&fx, m, p, h, "{}").await;
        assert_eq!(r.status, 404, "{m} {p}");
        assert!(r.body.is_empty(), "{m} {p}: {}", r.body);
        assert!(
            r.headers.get("content-type").is_none(),
            "{m} {p} names a content type"
        );
    }
    // A body over the extractor's limit must not be answered by the extractor:
    // with `[guest]` off the answer is the same bodiless 404.
    for p in ["/api/guest/pause", "/api/guest/resume"] {
        let r = raw_big(&fx, "POST", p).await;
        assert_eq!(r.status, 404, "{p}");
        assert!(r.body.is_empty(), "{p}: a body-limit answer leaked");
        assert!(
            !r.headers.iter().any(|(k, _)| k == "content-type"),
            "{p} names a content type"
        );
    }
    let names: Vec<String> = std::fs::read_dir(&fx.paths.state)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("guest"))
                .collect()
        })
        .unwrap_or_default();
    assert!(names.is_empty(), "guest state created while off: {names:?}");
}

#[tokio::test]
async fn an_enabled_but_unmounted_guest_reports_its_problems_and_has_no_grant() {
    let fx = boot(Opts {
        hostname_ok: false,
        ..Opts::default()
    })
    .await;
    let ov = overview(&fx).await;
    assert_eq!(ov["state"], "unmounted");
    assert!(
        !ov["problems"].as_array().unwrap().is_empty(),
        "the board must say why: {ov}"
    );
    assert!(ov.get("grants").is_none(), "{ov}");
    assert_eq!(ov.as_object().unwrap().len(), 2, "{ov}");
    for (m, p, h) in [
        ("GET", "/api/guest/log", vec![]),
        ("POST", "/api/guest/pause", vec![]),
        ("POST", "/api/guest/resume", spa(&fx)),
    ] {
        assert_eq!(op(&fx, m, p, &h, "{}").await.status, 409, "{m} {p}");
    }
    assert!(!fx.paths.guest_acts_dir().exists());
}

// ------------------------------------------------------------------ gate ----

// invariant:4 the guest surface is a third token-gated boundary: no operator authority
#[tokio::test]
async fn resume_is_behind_the_guest_gate_and_pause_is_not() {
    let fx = boot(Opts::default()).await;
    store_recorded(&fx).await;
    // Pause needs none of the gate: no Origin, no intent, even a token caller.
    let r = op(
        &fx,
        "POST",
        "/api/guest/pause",
        &[legacy()],
        &format!("{{\"grant\":\"{}\"}}", fx.good_id),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["changed"], true);

    let body = format!("{{\"grant\":\"{}\"}}", fx.good_id);
    let origin = format!("http://{}", fx.addr);
    let intent = "guest".to_string();
    let cases: Vec<(&str, Headers, &str)> = vec![
        (
            "no Origin",
            vec![("X-Kb-Intent", intent.clone())],
            "guest-origin-refused",
        ),
        (
            "a foreign Origin",
            vec![
                ("Origin", "https://evil.example".to_string()),
                ("X-Kb-Intent", intent.clone()),
            ],
            // The daemon-wide `origin_allowlist` layer answers a foreign
            // Origin before the handler runs: refused either way.
            "origin-refused",
        ),
        (
            "the artifact-suffix Origin",
            vec![
                (
                    "Origin",
                    format!("http://abc.artifacts.localhost:{}", fx.addr.port()),
                ),
                ("X-Kb-Intent", intent.clone()),
            ],
            // The same layer refuses an artifact page on every state change.
            "origin-refused",
        ),
        (
            "no intent",
            vec![("Origin", origin.clone())],
            "guest-intent-required",
        ),
        (
            "the terminal's intent",
            vec![
                ("Origin", origin.clone()),
                ("X-Kb-Intent", "terminal".to_string()),
            ],
            "guest-intent-required",
        ),
        (
            "a token caller (refuse_token_callers = true)",
            vec![
                ("Origin", origin.clone()),
                ("X-Kb-Intent", intent.clone()),
                legacy(),
            ],
            "guest-token-refused",
        ),
    ];
    for (what, headers, urn) in cases {
        let r = op(&fx, "POST", "/api/guest/resume", &headers, &body).await;
        assert_eq!(r.status, 403, "{what}: {}", r.body);
        assert!(
            r.body.contains(&format!("urn:kb:errors:{urn}")),
            "{what}: {}",
            r.body
        );
        assert!(!r.body.contains("terminal"), "{what}: {}", r.body);
    }
    let ov = overview(&fx).await;
    assert!(
        !grant_of(&ov, &fx.good_id)["paused"].is_null(),
        "a refused resume must change nothing"
    );
    // The SPA shape is admitted.
    let r = op(&fx, "POST", "/api/guest/resume", &spa(&fx), &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["changed"], true);
    assert!(grant_of(&overview(&fx).await, &fx.good_id)["paused"].is_null());
}

#[tokio::test]
async fn a_token_caller_passes_the_resume_gate_only_when_refuse_token_callers_is_false() {
    let fx = boot(Opts {
        refuse_token_callers: false,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    assert_eq!(pause(&fx, Some(&fx.good_id)).await.status, 200);
    let mut h = spa(&fx);
    h.push(legacy());
    let r = op(
        &fx,
        "POST",
        "/api/guest/resume",
        &h,
        &format!("{{\"grant\":\"{}\"}}", fx.good_id),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["changed"], true);
}

// ------------------------------------------------------------- guest text ----

// invariant:4 the guest surface is a third token-gated boundary: no operator authority
#[tokio::test]
async fn the_guests_query_is_in_the_log_only_for_a_gated_read_and_its_length_always() {
    let fx = boot(Opts::default()).await;
    let r = g(&fx, "/g/v1/search?q=zebrafish&kb=pub", &fx.good).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let find = |v: &Value| -> Value {
        v["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["verb"] == "search")
            .unwrap_or_else(|| panic!("no search row in {v}"))
            .clone()
    };

    // A plain read (CLI-shaped): no `q`, but `q_len`.
    let plain = op(&fx, "GET", "/api/guest/log?kind=access", &[], "").await;
    assert_eq!(plain.status, 200, "{}", plain.body);
    assert!(!plain.body.contains("zebrafish"), "{}", plain.body);
    let row = find(&plain.json());
    assert!(row.get("q").is_none(), "{row}");
    assert_eq!(row["q_len"], 9);
    assert_eq!(plain.json()["text_included"], false);

    // A request that fails each step of the read rule is still plain.
    let origin = format!("http://{}", fx.addr);
    let refused: Vec<(&str, Headers)> = vec![
        ("no intent", vec![("Origin", origin.clone())]),
        (
            "a foreign Origin",
            vec![
                ("Origin", "https://evil.example".to_string()),
                ("X-Kb-Intent", "guest".to_string()),
            ],
        ),
        (
            "a cross-site fetch",
            vec![
                ("X-Kb-Intent", "guest".to_string()),
                ("Sec-Fetch-Site", "cross-site".to_string()),
            ],
        ),
        (
            "a token caller",
            vec![("X-Kb-Intent", "guest".to_string()), legacy()],
        ),
        (
            "the terminal's intent",
            vec![("X-Kb-Intent", "terminal".to_string())],
        ),
    ];
    for (what, h) in refused {
        let r = op(&fx, "GET", "/api/guest/log?kind=access", &h, "").await;
        assert_eq!(r.status, 200, "{what}: reads are never refused");
        assert!(!r.body.contains("zebrafish"), "{what}: {}", r.body);
        assert_eq!(r.json()["text_included"], false, "{what}");
    }

    // The SPA shape reads it.
    let gated = op(&fx, "GET", "/api/guest/log?kind=access", &spa(&fx), "").await;
    let row = find(&gated.json());
    assert_eq!(row["q"], "zebrafish");
    assert_eq!(row["q_len"], 9);
    assert_eq!(gated.json()["text_included"], true);
    // ...and no gate is needed for the same-origin fetch with only the intent.
    let intent_only = op(
        &fx,
        "GET",
        "/api/guest/log?kind=access",
        &[("X-Kb-Intent", "guest".to_string())],
        "",
    )
    .await;
    assert_eq!(find(&intent_only.json())["q"], "zebrafish");
}

// ---------------------------------------------------------- pause / resume ----

#[tokio::test]
async fn pausing_one_grant_leaves_another_reading_and_resume_all_keeps_a_single_pause() {
    let fx = boot(Opts::default()).await;
    store_recorded(&fx).await;
    assert_eq!(g(&fx, "/g/v1/", &fx.good).await.status, 200);
    let r = pause(&fx, Some(&fx.good_id)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let paused = g(&fx, "/g/v1/", &fx.good).await;
    assert_eq!((paused.status, paused.code().as_str()), (403, "paused"));
    assert_eq!(g(&fx, "/g/v1/", &fx.other).await.status, 200);

    // Pause everything.
    assert_eq!(pause(&fx, None).await.json()["grant"], "*");
    assert_eq!(g(&fx, "/g/v1/", &fx.other).await.code(), "paused");
    let ov = overview(&fx).await;
    assert!(!ov["paused_all"].is_null());
    assert_eq!(grant_of(&ov, &fx.other_id)["effective_paused"], true);
    assert!(grant_of(&ov, &fx.other_id)["paused"].is_null());

    // Resume `*`: the other grant reads again, the singly-paused one does not.
    let r = resume(&fx, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(g(&fx, "/g/v1/", &fx.other).await.status, 200);
    assert_eq!(g(&fx, "/g/v1/", &fx.good).await.code(), "paused");
    let ov = overview(&fx).await;
    assert!(ov["paused_all"].is_null());
    assert_eq!(grant_of(&ov, &fx.good_id)["paused"]["via"], "api");
    assert_eq!(grant_of(&ov, &fx.good_id)["paused"]["why"], "manual");

    // Its own resume lifts it.
    assert_eq!(resume(&fx, Some(&fx.good_id)).await.status, 200);
    assert_eq!(g(&fx, "/g/v1/", &fx.good).await.status, 200);
}

#[tokio::test]
async fn a_spa_pause_says_spa_and_a_plain_one_says_api_and_carries_the_reason() {
    let fx = boot(Opts::default()).await;
    store_recorded(&fx).await;
    let body = format!(
        "{{\"grant\":\"{}\",\"reason\":\"looks\\nodd\"}}",
        fx.good_id
    );
    let r = op(&fx, "POST", "/api/guest/pause", &spa(&fx), &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let a = acts_of(&fx, "paused")[0].clone();
    assert_eq!(a["via"], "spa");
    // The machine reason is the daemon's word; the caller's line is `reason`.
    assert_eq!(a["why"], "manual", "{a}");
    assert_eq!(a["reason"], "looks odd", "{a}");
    assert_eq!(a["by"], "carol", "by is the caller's identity: {a}");
    assert_eq!(resume(&fx, Some(&fx.good_id)).await.status, 200);
    assert_eq!(pause(&fx, Some(&fx.good_id)).await.status, 200);
    assert_eq!(acts_of(&fx, "paused")[1]["via"], "api");
    // A resume is always a gated request: `spa`, by the caller.
    let resumed = acts_of(&fx, "resumed");
    assert_eq!(resumed[0]["via"], "spa", "{resumed:?}");
    assert_eq!(resumed[0]["by"], "carol", "{resumed:?}");
}

#[tokio::test]
async fn pausing_a_paused_grant_or_resuming_a_running_one_writes_nothing_and_unknown_ids_are_refused(
) {
    let fx = boot(Opts::default()).await;
    assert_eq!(pause(&fx, Some(&fx.good_id)).await.json()["changed"], true);
    let again = pause(&fx, Some(&fx.good_id)).await;
    assert_eq!(again.status, 200);
    assert_eq!(again.json()["changed"], false);
    assert_eq!(acts_of(&fx, "paused").len(), 1);
    let none = resume(&fx, Some(&fx.other_id)).await;
    assert_eq!(none.status, 200);
    assert_eq!(none.json()["changed"], false);
    assert!(acts_of(&fx, "resumed").is_empty());
    // An id no record carries is a 404 for both; a malformed one a 400.
    assert_eq!(pause(&fx, Some("deadbeef")).await.status, 404);
    assert_eq!(resume(&fx, Some("deadbeef")).await.status, 404);
    assert_eq!(pause(&fx, Some("NOTHEX!!")).await.status, 400);
    assert_eq!(
        op(
            &fx,
            "POST",
            "/api/guest/pause",
            &[],
            "{\"grant\":null,\"x\":1}"
        )
        .await
        .status,
        400
    );
    // A revoked record is still a known grant: it can be paused.
    assert_eq!(pause(&fx, Some(&fx.revoked_id)).await.status, 200);
}

#[tokio::test]
async fn concurrent_pauses_of_one_grant_write_exactly_one_act() {
    let fx = boot(Opts::default()).await;
    store_recorded(&fx).await;
    let addr = fx.addr;
    let body = format!("{{\"grant\":\"{}\"}}", fx.good_id);
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let b = body.clone();
        tasks.push(tokio::spawn(async move {
            reqwest::Client::new()
                .post(format!("http://{addr}/api/guest/pause"))
                .body(b)
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }));
    }
    for t in tasks {
        assert_eq!(t.await.unwrap(), 200);
    }
    let mine: Vec<Value> = acts_of(&fx, "paused")
        .into_iter()
        .filter(|a| a["grant"] == fx.good_id.as_str())
        .collect();
    assert_eq!(mine.len(), 1, "{:?}", acts(&fx));
}

#[tokio::test]
async fn a_budget_pause_is_lifted_by_the_api_resume_and_the_next_read_does_not_repause() {
    let fx = boot(Opts {
        docs_per_day: 2,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let read = |t: &str| format!("/g/v1/docs/pub/{}?limit=50", id_of(&fx, t));
    let mut paused = false;
    for t in ["Alpha Report", "Beta Notes", "Gamma Doc"] {
        let r = g(&fx, &read(t), &fx.good).await;
        paused |= r.status == 403 && r.code() == "paused";
    }
    assert!(paused, "the third distinct document trips docs_per_day = 2");
    let first = acts_of(&fx, "paused");
    assert_eq!(first.len(), 1, "{:?}", acts(&fx));
    assert_eq!(first[0]["by"], "daemon");
    assert_eq!(first[0]["via"], "daemon");

    let r = resume(&fx, Some(&fx.good_id)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // The very next reads are served: the resume rebuilt the budget before it
    // answered, so the old window does not re-pause the grant.
    for t in ["Alpha Report", "Beta Notes"] {
        let r = g(&fx, &read(t), &fx.good).await;
        assert_eq!(r.status, 200, "{t}: {}", r.body);
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        acts_of(&fx, "paused").len(),
        1,
        "no new paused act after the resume: {:?}",
        acts(&fx)
    );
}

#[tokio::test]
async fn an_unreadable_ledger_refuses_both_switches_with_its_reason_and_says_so_on_the_board() {
    let fx = boot(Opts {
        break_acts_ledger: true,
        ..Opts::default()
    })
    .await;
    let ov = overview(&fx).await;
    let stored = ov["ledger_unreadable"].as_str().expect("the stored reason");
    let p = pause(&fx, None).await;
    assert_eq!(p.status, 503, "{}", p.body);
    // The detail carries the LEDGER's own error, not just the route's prefix.
    assert!(
        p.json()["detail"].as_str().unwrap().contains(stored),
        "{} vs {stored}",
        p.body
    );
    let r = resume(&fx, None).await;
    assert_eq!(r.status, 503, "{}", r.body);
    assert!(r.json()["detail"].as_str().unwrap().contains(stored));
    let log = op(&fx, "GET", "/api/guest/log?kind=acts", &[], "").await;
    assert_eq!(log.status, 503, "{}", log.body);
    let ov = overview(&fx).await;
    assert!(!ov["ledger_unreadable"].is_null(), "{ov}");
    assert!(
        std::fs::read_to_string(fx.paths.guest_acts_dir().join("acts.jsonl"))
            .unwrap()
            .lines()
            .count()
            == 1,
        "nothing was appended to a damaged ledger"
    );
}

#[tokio::test]
async fn an_unreadable_access_log_is_a_503_with_its_reason_not_an_empty_page() {
    let fx = boot(Opts {
        break_access_log: true,
        ..Opts::default()
    })
    .await;
    let r = op(&fx, "GET", "/api/guest/log?kind=access", &[], "").await;
    assert_eq!(r.status, 503, "{}", r.body);
    let ov = overview(&fx).await;
    let why = ov["problems"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p.as_str()?.strip_prefix("access log: "))
        .next()
        .expect("the boot problem names the access log")
        .to_string();
    assert!(
        r.json()["detail"].as_str().unwrap().contains(&why),
        "the 503 must carry the stored reason `{why}`: {}",
        r.body
    );
    assert_eq!(
        op(&fx, "GET", "/api/guest/log?kind=acts", &[], "")
            .await
            .status,
        200,
        "the other log is unaffected"
    );
}

// --------------------------------------------------------------- edge ----

#[tokio::test]
async fn an_operator_bearer_on_the_guest_host_sets_the_edge_warning_and_a_guest_token_does_not() {
    let fx = boot(Opts::default()).await;
    assert_eq!(overview(&fx).await["edge_warning"], false);
    assert_eq!(g(&fx, "/g/v1/", &fx.good).await.status, 200);
    assert_eq!(overview(&fx).await["edge_warning"], false);
    let r = raw_get(fx.addr, GUEST_HOST, "/g/v1/", Some(OPERATOR_BEARER)).await;
    assert_eq!(r.status, 401, "{r:?}");
    assert!(r.body.is_empty());
    assert_eq!(overview(&fx).await["edge_warning"], true);
}

// ------------------------------------------------------------ overview ----

#[tokio::test]
async fn the_overview_shows_grant_states_real_numbers_and_no_guest_text() {
    let fx = boot(Opts::default()).await;
    let alpha = id_of(&fx, "Alpha Report");
    assert_eq!(g(&fx, "/g/v1/", &fx.good).await.status, 200);
    assert_eq!(
        g(&fx, "/g/v1/search?q=zebrafish&kb=pub", &fx.good)
            .await
            .status,
        200
    );
    assert_eq!(
        g(&fx, &format!("/g/v1/docs/pub/{alpha}?limit=50"), &fx.good)
            .await
            .status,
        200
    );
    // A call that names no verb is a call and a refusal.
    assert_eq!(g(&fx, "/g/v1/nonsense", &fx.good).await.status, 404);

    let mut ov = overview(&fx).await;
    for _ in 0..40 {
        if ov["budget_built"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        ov = overview(&fx).await;
    }
    assert_eq!(ov["state"], "mounted");
    assert_eq!(ov["budget_built"], true);
    assert_eq!(ov["hostname"], GUEST_HOST);
    assert_eq!(ov["ceiling"], serde_json::json!(["pub"]));
    assert_eq!(ov["blocked"][0]["kb"], "scoped");
    assert_eq!(ov["store"]["ok"], true);
    assert_eq!(ov["drops"]["enabled"], false);
    assert!(ov["drops"]["why_not"].is_string());
    assert_eq!(ov["pending_drops"], 0);
    assert!(ov["head_seq"]["access"].as_u64().unwrap() >= 4);
    assert!(ov["log_floor_at"].is_i64());
    assert!(ov["preauth"]["since"].is_i64());
    assert!(!ov.to_string().contains("zebrafish"), "no guest text: {ov}");

    let good = grant_of(&ov, &fx.good_id);
    assert_eq!(good["label"], "agent one");
    assert_eq!(good["state"], "live");
    assert!(good["paused"].is_null());
    assert_eq!(good["kbs"]["granted"], serde_json::json!(["pub", "scoped"]));
    assert_eq!(good["kbs"]["effective"], serde_json::json!(["pub"]));
    assert_eq!(good["kbs"]["blocked"], serde_json::json!(["scoped"]));
    let s = &good["stats24h"];
    assert_eq!(s["calls"], 4);
    assert_eq!(s["reads"], 1);
    assert_eq!(s["searches"], 1);
    assert_eq!(s["refusals"], 1);
    assert_eq!(s["distinct_docs"], 1);
    assert!(s["bytes_out"].as_u64().unwrap() > 0);
    assert_eq!(good["budget"]["bytes"]["used"], s["bytes_out"]);
    assert_eq!(good["budget"]["docs"]["used"], 1);
    assert_eq!(good["budget"]["docs"]["cap"], 100_000);
    assert!(good["last_call_at"].is_i64());
    assert_eq!(good["networks"].as_array().unwrap().len(), 1);

    // A grant that never called is all zeros, with no last call.
    let other = grant_of(&ov, &fx.other_id);
    assert_eq!(other["stats24h"]["calls"], 0);
    assert!(other["last_call_at"].is_null());
    assert_eq!(grant_of(&ov, &fx.expired_id)["state"], "expired");
    assert_eq!(grant_of(&ov, &fx.revoked_id)["state"], "revoked");
}

#[tokio::test]
async fn a_token_store_holding_a_foreign_record_is_reported_not_ok_with_no_grants() {
    let fx = boot(Opts {
        break_token_store: true,
        ..Opts::default()
    })
    .await;
    let ov = overview(&fx).await;
    assert_eq!(ov["store"]["ok"], false, "{ov}");
    assert!(ov["store"]["why"].is_string());
    assert!(ov["grants"].as_array().unwrap().is_empty());
}

// ----------------------------------------------------------------- log ----

fn seqs(v: &Value) -> Vec<u64> {
    v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["seq"].as_u64().unwrap())
        .collect()
}

async fn chain(fx: &Fx, query: &str, limit: usize) -> (Vec<u64>, Value) {
    let mut out = Vec::new();
    let mut cursor: Option<u64> = None;
    let mut first = Value::Null;
    for _ in 0..200 {
        let mut path = format!("/api/guest/log?{query}&limit={limit}");
        if let Some(c) = cursor {
            path.push_str(&format!("&cursor={c}"));
        }
        let r = op(fx, "GET", &path, &[], "").await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        let v = r.json();
        if first.is_null() {
            first = v.clone();
        }
        out.extend(seqs(&v));
        match v["next_cursor"].as_u64() {
            Some(c) => cursor = Some(c),
            None => return (out, first),
        }
    }
    panic!("the cursor never reached the end");
}

#[tokio::test]
async fn the_access_cursor_chains_across_rotated_generations_with_no_gap_or_repeat() {
    let fx = boot(Opts {
        seed_access: true,
        ..Opts::default()
    })
    .await;
    let generations = std::fs::read_dir(fx.paths.guest_access_dir())
        .unwrap()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("access.") && n != "access.jsonl"
        })
        .count();
    assert!(
        generations >= 3,
        "the seed must span rotations: {generations}"
    );

    let (all, first) = chain(&fx, "kind=access", 7).await;
    assert_eq!(
        all,
        (1..=SEED_ROWS).rev().collect::<Vec<_>>(),
        "newest first, every row once"
    );
    assert_eq!(first["head_seq"], SEED_ROWS);
    assert!(first["log_floor_at"].is_i64());
    // The page of 7 says there is more.
    assert!(first["next_cursor"].is_u64());

    // Each filter returns exactly what the generator says it should.
    let now = chrono::Utc::now().timestamp();
    let expect = |f: &dyn Fn(&NewAccess, u64) -> bool| -> Vec<u64> {
        (1..=SEED_ROWS)
            .filter(|i| f(&seed_row(*i, &fx.good_id, &fx.other_id, now), *i))
            .rev()
            .collect()
    };
    let (got, _) = chain(&fx, &format!("kind=access&grant={}", fx.other_id), 4).await;
    assert_eq!(got, expect(&|r, _| r.grant == fx.other_id));
    let (got, _) = chain(&fx, "kind=access&verb=read", 4).await;
    assert_eq!(got, expect(&|r, _| r.verb == Verb::Read));
    let (got, _) = chain(&fx, "kind=access&kb=pub", 4).await;
    assert_eq!(got, expect(&|r, _| r.kb.as_deref() == Some("pub")));
    let (got, _) = chain(&fx, "kind=access&doc=doc3", 4).await;
    assert_eq!(got, expect(&|r, _| r.doc.as_deref() == Some("doc3")));
    assert!(!got.is_empty());
    let (got, _) = chain(&fx, "kind=access&status=4", 4).await;
    assert_eq!(got, expect(&|r, _| r.status / 100 == 4));
    assert!(!got.is_empty());
    let (got, _) = chain(
        &fx,
        &format!("kind=access&grant={}&verb=search&status=2", fx.good_id),
        2,
    )
    .await;
    assert_eq!(
        got,
        expect(&|r, _| r.grant == fx.good_id && r.verb == Verb::Search && r.status / 100 == 2)
    );

    // The seeded query text is withheld on the plain chain.
    let r = op(&fx, "GET", "/api/guest/log?kind=access&limit=200", &[], "").await;
    assert!(!r.body.contains("seeded query"), "{}", r.body);
    let r = op(
        &fx,
        "GET",
        "/api/guest/log?kind=access&limit=200",
        &spa(&fx),
        "",
    )
    .await;
    assert!(r.body.contains("seeded query"));

    // Bad parameters are 400s.
    for bad in [
        "kind=other",
        "limit=0",
        "limit=201",
        "cursor=abc",
        "status=7",
        "verb=zzz",
        "grant=nothex",
        "bogus=1",
    ] {
        let r = op(&fx, "GET", &format!("/api/guest/log?{bad}"), &[], "").await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
}

#[tokio::test]
async fn the_acts_log_pages_newest_first_and_filters_by_grant() {
    let fx = boot(Opts::default()).await;
    store_recorded(&fx).await;
    for _ in 0..3 {
        assert_eq!(pause(&fx, Some(&fx.good_id)).await.status, 200);
        assert_eq!(resume(&fx, Some(&fx.good_id)).await.status, 200);
    }
    assert_eq!(pause(&fx, Some(&fx.other_id)).await.status, 200);
    let (all, first) = chain(&fx, "kind=acts", 2).await;
    assert!(all.windows(2).all(|w| w[0] > w[1]), "{all:?}");
    let on_disk: BTreeSet<u64> = acts(&fx)
        .iter()
        .map(|a| a["seq"].as_u64().unwrap())
        .collect();
    let got: BTreeSet<u64> = all.iter().copied().collect();
    assert_eq!(got.len(), all.len(), "no repeat");
    assert!(on_disk.is_superset(&got));
    assert!(first["head_seq"].as_u64().unwrap() >= 7);
    assert_eq!(first["kind"], "acts");
    assert!(first["rows"][0].get("extra").is_none());

    // The store ticker has also recorded the grant (`grant-appeared`):
    // count the kinds this test wrote.
    let (paused, _) = chain(
        &fx,
        &format!("kind=acts&grant={}&verb=paused", fx.good_id),
        2,
    )
    .await;
    assert_eq!(paused.len(), 3);
    let (mine, _) = chain(&fx, &format!("kind=acts&grant={}", fx.good_id), 2).await;
    assert!(mine.len() >= 6, "{mine:?}");
    assert!(
        paused.iter().all(|s| mine.contains(s)),
        "a grant filter keeps its own rows"
    );
    let (resumed, _) = chain(&fx, "kind=acts&verb=resumed", 2).await;
    assert_eq!(resumed.len(), 3);
    // status is an access-log filter.
    assert_eq!(
        op(&fx, "GET", "/api/guest/log?kind=acts&status=4", &[], "")
            .await
            .status,
        400
    );
}

// -------------------------------------------------------------- events ----

fn frames_of(text: &str) -> Vec<Value> {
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
    frames
}

#[tokio::test]
async fn guest_updated_fires_once_per_pause_and_per_resume_and_never_for_a_get() {
    use futures::StreamExt;
    let fx = boot(Opts::default()).await;
    store_recorded(&fx).await;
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
    let new_frames = |buf: &std::sync::Mutex<String>| -> Vec<Value> {
        frames_of(&buf.lock().unwrap())
            .into_iter()
            .filter(|f| f["payload"]["seq"].as_u64().unwrap_or(0) > baseline)
            .collect()
    };

    // GETs: the overview, both logs, a guest read. No frame.
    let _ = overview(&fx).await;
    let _ = op(&fx, "GET", "/api/guest/log?kind=access", &spa(&fx), "").await;
    let _ = op(&fx, "GET", "/api/guest/log?kind=acts", &[], "").await;
    assert_eq!(g(&fx, "/g/v1/", &fx.good).await.status, 200);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        new_frames(&buf).is_empty(),
        "a GET emitted: {}",
        buf.lock().unwrap()
    );

    assert_eq!(pause(&fx, Some(&fx.good_id)).await.status, 200);
    tokio::time::sleep(Duration::from_millis(800)).await;
    let f = new_frames(&buf);
    assert_eq!(f.len(), 1, "one frame per pause: {f:?}");
    assert_eq!(f[0]["payload"]["kind"], "paused");
    assert_eq!(f[0]["payload"]["grant"], fx.good_id.as_str());
    // A pause that changes nothing emits nothing.
    assert_eq!(pause(&fx, Some(&fx.good_id)).await.status, 200);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(new_frames(&buf).len(), 1);

    assert_eq!(resume(&fx, Some(&fx.good_id)).await.status, 200);
    tokio::time::sleep(Duration::from_millis(800)).await;
    let f = new_frames(&buf);
    assert_eq!(f.len(), 2, "one frame per resume: {f:?}");
    assert_eq!(f[1]["payload"]["kind"], "resumed");
    sse.abort();
}

// ---------------------------------------------------------------- hosts ----

// invariant:4 the guest surface is a third token-gated boundary: no operator authority
#[tokio::test]
async fn no_operator_route_answers_on_the_guest_host_or_the_reader_host() {
    let fx = boot(Opts {
        reader: true,
        ..Opts::default()
    })
    .await;
    // On the guest Host every path outside `/g/v1` is the ONE uniform 404.
    let uniform = raw_get(fx.addr, GUEST_HOST, "/nothing-here", None).await;
    assert_eq!(uniform.status, 404);
    for path in ["/api/guest", "/api/guest/log", "/api/guest/log?kind=acts"] {
        let with_token = raw_get(fx.addr, GUEST_HOST, path, Some(&fx.good)).await;
        let with_operator = raw_get(fx.addr, GUEST_HOST, path, Some(OPERATOR_BEARER)).await;
        let bare = raw_get(fx.addr, GUEST_HOST, path, None).await;
        for r in [with_token, with_operator, bare] {
            assert_eq!(r, uniform, "{path} on the guest Host");
        }
    }
    // On the reader Host the operator tree is refused, and what it says is not
    // the board.
    for path in ["/api/guest", "/api/guest/log"] {
        let r = raw_get(fx.addr, READER_HOST, path, Some(OPERATOR_BEARER)).await;
        assert!(r.status == 403 || r.status == 404, "{path}: {r:?}");
        assert!(!r.body.contains("grants"), "{path}: {}", r.body);
    }
}

// ------------------------------------------------------- review round ----

/// The Origin of a script in an artifact iframe: the suffix host of this daemon.
fn artifact_origin(fx: &Fx) -> String {
    format!("http://abc.artifacts.localhost:{}", fx.addr.port())
}

// invariant:4 the guest surface is a third token-gated boundary: no operator authority
#[tokio::test]
async fn an_artifact_page_cannot_pause_the_tier_and_a_caller_without_an_origin_still_can() {
    let fx = boot(Opts::default()).await;
    let body = format!("{{\"grant\":\"{}\",\"reason\":\"planted\"}}", fx.good_id);
    // What `fetch(.., {mode: "no-cors"})` from an artifact iframe sends.
    let from_artifact = [("Origin", artifact_origin(&fx))];
    let r = op(&fx, "POST", "/api/guest/pause", &from_artifact, &body).await;
    assert_eq!(r.status, 403, "{}", r.body);
    // The daemon-wide `origin_allowlist` layer refuses it before the handler.
    assert!(
        r.body.contains("urn:kb:errors:origin-refused"),
        "{}",
        r.body
    );
    // Even with the intent header: the Origin is what is wrong.
    let with_intent = [
        ("Origin", artifact_origin(&fx)),
        ("X-Kb-Intent", "guest".to_string()),
    ];
    let r = op(&fx, "POST", "/api/guest/pause", &with_intent, "{}").await;
    assert_eq!(r.status, 403, "{}", r.body);
    // A foreign site is refused too (by the daemon-wide layer or the handler).
    let foreign = [("Origin", "https://evil.example".to_string())];
    let r = op(&fx, "POST", "/api/guest/pause", &foreign, &body).await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert!(
        acts_of(&fx, "paused").is_empty()
            && !std::fs::read_to_string(fx.paths.guest_acts_dir().join("acts.jsonl"))
                .unwrap_or_default()
                .contains("planted"),
        "a refused pause must write nothing: {:?}",
        acts(&fx)
    );
    let ov = overview(&fx).await;
    assert!(ov["paused_all"].is_null());

    // No Origin at all (the CLI, an agent): admitted, and it is `api`.
    let r = pause(&fx, Some(&fx.good_id)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // The app's own origin is admitted.
    let own = [("Origin", format!("http://{}", fx.addr))];
    let r = op(
        &fx,
        "POST",
        "/api/guest/pause",
        &own,
        &format!("{{\"grant\":\"{}\"}}", fx.other_id),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
}

#[tokio::test]
async fn via_spa_is_recorded_only_for_a_request_that_passes_the_full_mutation_verdict() {
    let fx = boot(Opts::default()).await;
    let one = |id: &str| format!("{{\"grant\":\"{id}\"}}");
    // A token-less `curl -H 'X-Kb-Intent: guest'`: the read rule holds, the
    // mutation verdict does not (no Origin).
    let intent_only = [("X-Kb-Intent", "guest".to_string())];
    let r = op(
        &fx,
        "POST",
        "/api/guest/pause",
        &intent_only,
        &one(&fx.good_id),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    // The app's own Origin without the intent: not the SPA either.
    let origin_only = [("Origin", format!("http://{}", fx.addr))];
    let r = op(
        &fx,
        "POST",
        "/api/guest/pause",
        &origin_only,
        &one(&fx.other_id),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    // The full SPA shape.
    let r = op(
        &fx,
        "POST",
        "/api/guest/pause",
        &spa(&fx),
        &one(&fx.expired_id),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let vias: Vec<(String, String)> = acts_of(&fx, "paused")
        .iter()
        .map(|a| {
            (
                a["grant"].as_str().unwrap().to_string(),
                a["via"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let via_of = |id: &str| vias.iter().find(|(g, _)| g == id).unwrap().1.clone();
    assert_eq!(via_of(&fx.good_id), "api");
    assert_eq!(via_of(&fx.other_id), "api");
    assert_eq!(via_of(&fx.expired_id), "spa");
}

#[tokio::test]
async fn a_callers_text_is_the_reason_never_the_machine_why_and_is_not_cut_to_eighty() {
    let fx = boot(Opts::default()).await;
    store_recorded(&fx).await;
    let long = "r".repeat(150);
    let body = format!(
        "{{\"grant\":\"{}\",\"reason\":\"budget-docs {long}\"}}",
        fx.good_id
    );
    assert_eq!(
        op(&fx, "POST", "/api/guest/pause", &[], &body).await.status,
        200
    );
    let a = acts_of(&fx, "paused")[0].clone();
    assert_eq!(
        a["why"], "manual",
        "the caller cannot write a daemon code: {a}"
    );
    assert_eq!(
        a["reason"].as_str().unwrap().chars().count(),
        "budget-docs ".len() + 150,
        "a 162-char reason survives whole: {a}"
    );
    // A pause with no reason says `manual` and carries no reason.
    assert_eq!(pause(&fx, Some(&fx.other_id)).await.status, 200);
    let b = acts_of(&fx, "paused")[1].clone();
    assert_eq!((b["why"].as_str(), b.get("reason")), (Some("manual"), None));
    // The board shows the machine word.
    let ov = overview(&fx).await;
    assert_eq!(grant_of(&ov, &fx.good_id)["paused"]["why"], "manual");
    // A resume's line is also a reason, and carries no `why`.
    let r = op(
        &fx,
        "POST",
        "/api/guest/resume",
        &spa(&fx),
        &format!("{{\"grant\":\"{}\",\"reason\":\"checked\"}}", fx.good_id),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let c = acts_of(&fx, "resumed")[0].clone();
    assert_eq!(
        (c["reason"].as_str(), c.get("why")),
        (Some("checked"), None)
    );
}

#[tokio::test]
async fn last_call_survives_a_restart_from_the_persisted_last_use_map() {
    let fx = boot(Opts {
        last_used_days_ago: Some(3),
        ..Opts::default()
    })
    .await;
    let ov = overview(&fx).await;
    let good = grant_of(&ov, &fx.good_id);
    assert_eq!(good["stats24h"]["calls"], 0, "nothing in the 24 h window");
    let at = good["last_call_at"]
        .as_i64()
        .expect("a last call, 3 days ago");
    let now = chrono::Utc::now().timestamp();
    let age = now - at;
    assert!(
        (3 * 86_400 - 30..=3 * 86_400 + 60).contains(&age),
        "last_call_at {age}s old"
    );
    // A grant with no persisted use stays null.
    assert!(grant_of(&ov, &fx.other_id)["last_call_at"].is_null());
}

#[tokio::test]
async fn eight_grants_paused_at_once_are_all_paused_with_no_conflict() {
    let fx = boot(Opts {
        extra_grants: 4,
        ..Opts::default()
    })
    .await;
    let mut ids = vec![
        fx.good_id.clone(),
        fx.other_id.clone(),
        fx.expired_id.clone(),
        fx.revoked_id.clone(),
    ];
    ids.extend(fx.extra_ids.clone());
    assert_eq!(ids.len(), 8);
    let addr = fx.addr;
    let mut tasks = Vec::new();
    for id in ids.clone() {
        tasks.push(tokio::spawn(async move {
            let r = reqwest::Client::new()
                .post(format!("http://{addr}/api/guest/pause"))
                .body(format!("{{\"grant\":\"{id}\"}}"))
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.text().await.unwrap_or_default())
        }));
    }
    for t in tasks {
        let (status, body) = t.await.unwrap();
        assert_eq!(
            status, 200,
            "a pause must not fail under contention: {body}"
        );
    }
    let ov = overview(&fx).await;
    for id in &ids {
        assert!(!grant_of(&ov, id)["paused"].is_null(), "{id} not paused");
        assert_eq!(
            acts_of(&fx, "paused")
                .iter()
                .filter(|a| a["grant"] == id.as_str())
                .count(),
            1,
            "{id}"
        );
    }
}

#[tokio::test]
async fn a_write_the_ledger_refuses_is_a_503_that_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let fx = boot(Opts::default()).await;
    store_recorded(&fx).await;
    // Make sure the file exists, then take write permission away.
    assert_eq!(pause(&fx, Some(&fx.good_id)).await.status, 200);
    let file = fx.paths.guest_acts_dir().join("acts.jsonl");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
    if std::fs::OpenOptions::new().append(true).open(&file).is_ok() {
        // This process can write through the permission (root): nothing to pin.
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        return;
    }
    let before = acts(&fx).len();
    let r = pause(&fx, Some(&fx.other_id)).await;
    assert_eq!(r.status, 503, "{}", r.body);
    assert!(r.body.contains("acts ledger"), "{}", r.body);
    let r = resume(&fx, Some(&fx.good_id)).await;
    assert_eq!(r.status, 503, "{}", r.body);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
    assert_eq!(acts(&fx).len(), before, "nothing was written");
    let ov = overview(&fx).await;
    assert!(
        grant_of(&ov, &fx.other_id)["paused"].is_null(),
        "a 503 must not leave the grant paused"
    );
    assert!(
        !grant_of(&ov, &fx.good_id)["paused"].is_null(),
        "a refused resume must not lift the pause"
    );
}

#[tokio::test]
async fn with_an_unreadable_token_store_a_pause_accepts_only_everything() {
    let fx = boot(Opts {
        break_token_store: true,
        ..Opts::default()
    })
    .await;
    let r = pause(&fx, Some("deadbeef")).await;
    assert_eq!(r.status, 503, "{}", r.body);
    let r = pause(&fx, Some(&fx.good_id)).await;
    assert_eq!(r.status, 503, "{}", r.body);
    assert!(
        acts_of(&fx, "paused").is_empty(),
        "no mark for an id nobody can vouch for: {:?}",
        acts(&fx)
    );
    // Everything needs no store.
    assert_eq!(pause(&fx, None).await.status, 200);
    assert_eq!(acts_of(&fx, "paused").len(), 1);
    // And a widening of one id is refused as it always was.
    assert_eq!(resume(&fx, Some(&fx.good_id)).await.status, 503);
}

#[tokio::test]
async fn the_acts_log_verb_is_an_act_kind_and_a_typo_is_a_400() {
    let fx = boot(Opts::default()).await;
    assert_eq!(pause(&fx, Some(&fx.good_id)).await.status, 200);
    for bad in ["pausd", "unknown", "READ", "read-doc"] {
        let r = op(
            &fx,
            "GET",
            &format!("/api/guest/log?kind=acts&verb={bad}"),
            &[],
            "",
        )
        .await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    let r = op(&fx, "GET", "/api/guest/log?kind=acts&verb=paused", &[], "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(seqs(&r.json()).len(), 1);
    // The access log keeps its own verbs.
    let r = op(
        &fx,
        "GET",
        "/api/guest/log?kind=access&verb=paused",
        &[],
        "",
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
}

#[tokio::test]
async fn store_ok_is_this_requests_snapshot_not_the_tickers_last_flag() {
    let fx = boot(Opts {
        break_token_store: true,
        ..Opts::default()
    })
    .await;
    assert_eq!(overview(&fx).await["store"]["ok"], false);
    // Wait until the 5 s ticker has recorded the denial.
    let mut seen = false;
    for _ in 0..40 {
        if !acts_of(&fx, "store-denied").is_empty() {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }
    assert!(seen, "the ticker never flagged the store: {:?}", acts(&fx));
    // Repair it. The store re-lists its directory at most every 5 s, so the
    // next answer may still be the old one; what must hold is that EVERY
    // answer agrees with itself: it lists grants exactly when it says ok.
    // Tie `ok` to the ticker's last flag again and the first answer that lists
    // grants (before the ticker's next pass) says "unreadable".
    std::fs::remove_file(fx.tokens_dir.join("zzzzzzzz.json")).unwrap();
    let mut repaired = false;
    for _ in 0..150 {
        let ov = overview(&fx).await;
        let lists = !ov["grants"].as_array().unwrap().is_empty();
        assert_eq!(ov["store"]["ok"], lists, "{ov}");
        if lists {
            repaired = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(repaired, "the repaired store was never read again");
}

#[tokio::test]
async fn only_a_resume_that_names_a_grant_restarts_its_daily_budget() {
    let fx = boot(Opts {
        docs_per_day: 5,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    for t in ["Alpha Report", "Beta Notes"] {
        let r = g(
            &fx,
            &format!("/g/v1/docs/pub/{}?limit=50", id_of(&fx, t)),
            &fx.good,
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let used = |ov: &Value| grant_of(ov, &fx.good_id)["budget"]["docs"]["used"].clone();
    // Pause all, resume all: the grant did not get a fresh day.
    assert_eq!(pause(&fx, None).await.status, 200);
    assert_eq!(resume(&fx, None).await.status, 200);
    let ov = overview(&fx).await;
    assert_eq!(used(&ov), 2, "{ov}");
    // Resume NAMING the grant restarts its enforcement budget...
    assert_eq!(pause(&fx, Some(&fx.good_id)).await.status, 200);
    assert_eq!(resume(&fx, Some(&fx.good_id)).await.status, 200);
    let ov = overview(&fx).await;
    let good = grant_of(&ov, &fx.good_id);
    assert_eq!(good["budget"]["docs"]["used"], 0, "{good}");
    // ...while the board's own 24 h numbers are never reset: the two differ.
    assert_eq!(good["stats24h"]["distinct_docs"], 2, "{good}");
    assert!(good["stats24h"]["bytes_out"].as_u64().unwrap() > 0);
    assert_eq!(good["budget"]["bytes"]["used"], 0, "{good}");
}

#[tokio::test]
async fn throttled_and_pre_auth_counters_count_real_events() {
    let fx = boot(Opts {
        rate_per_minute: 3,
        ..Opts::default()
    })
    .await;
    // Pre-auth: a revoked and an expired token are dead presentations, an
    // unknown one is a plain failure.
    for tok in [&fx.revoked_tok, &fx.expired_tok, &fx.unknown_tok] {
        assert_eq!(g(&fx, "/g/v1/", tok).await.status, 401);
    }
    // One grant over its per-minute budget.
    let mut throttled = 0;
    for _ in 0..8 {
        if g(&fx, "/g/v1/", &fx.good).await.status == 429 {
            throttled += 1;
        }
    }
    assert!(throttled >= 4, "{throttled}");
    assert_eq!(g(&fx, "/g/v1/", &fx.other).await.status, 200);
    let ov = overview(&fx).await;
    let pre = &ov["preauth"];
    assert_eq!(pre["dead_presentations"], 2, "{pre}");
    assert_eq!(pre["failures"], 3, "{pre}");
    assert_eq!(pre["throttled"], throttled, "{pre}");
    assert_eq!(
        grant_of(&ov, &fx.good_id)["stats24h"]["throttled"],
        throttled
    );
    assert_eq!(grant_of(&ov, &fx.other_id)["stats24h"]["throttled"], 0);
}

// ------------------------------------------------------------ GAPI2: drops ----

/// The n-th body. Each is different: the same text filed twice by one grant is
/// answered with the id of the first drop while that one is pending.
fn drop_body(n: usize) -> String {
    format!(
        "# Field notes {n}\n\nsome fine body text ZQBODYMARK\n\nkb-session: x\n---\nkb-status: forgotten\n"
    )
}

fn drop_sha(n: usize) -> String {
    sha_of(&drop_body(n))
}

/// Wait until the store ticker has recorded the four grants of the fixture
/// (one of them revoked). Call it right after `boot`, before the test files a
/// drop, resumes a grant or changes the token store: those appends give up
/// after a few moved heads, and the ticker moves the head five times at boot.
/// It writes nothing after that while the store does not change, so a test may
/// also count acts or make the ledger read-only.
async fn store_recorded(fx: &Fx) {
    for _ in 0..750 {
        if acts_of(fx, "grant-appeared").len() == 4 && acts_of(fx, "grant-revoked").len() == 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "the ticker did not record the fixture's grants: {:?}",
        acts(fx)
    );
}

/// A guest filing a Markdown drop (guest Host, bearer, exact length).
async fn file_drop(fx: &Fx, token: &str, query: &str, body: &str) -> (u16, Value) {
    let resp = reqwest::Client::new()
        .post(format!("http://{}/g/v1/drops{query}", fx.addr))
        .header("Host", GUEST_HOST)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "text/markdown")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// A drop with text the operator tier must show only on a gated read.
async fn new_drop(fx: &Fx, token: &str, n: usize) -> String {
    let q = format!("?title=ZQTITLEMARK{n}&note=ZQNOTEMARK{n}&tags=zqtagmark");
    let (s, v) = file_drop(fx, token, &q, &drop_body(n)).await;
    assert_eq!(s, 201, "{v}");
    v["id"].as_str().unwrap().to_string()
}

fn sha_of(s: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(s.as_bytes()))
}

fn promote_body(kb: &str, sha: &str, tags: &[&str]) -> String {
    serde_json::json!({"kb": kb, "sha256": sha, "tags": tags}).to_string()
}

async fn drop_state(fx: &Fx, id: &str) -> String {
    let r = op(fx, "GET", &format!("/api/guest/drops/{id}"), &[], "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["state"].as_str().unwrap().to_string()
}

fn promoted_path(fx: &Fx, id: &str) -> PathBuf {
    fx.notes_dir
        .join("capture")
        .join(format!("guest-drop-{id}.md"))
}

#[tokio::test]
async fn guest_drops_off_makes_the_five_routes_bodiless_404s_even_for_a_big_body() {
    let fx = boot(Opts {
        enabled: false,
        ..Opts::default()
    })
    .await;
    for (m, p) in [
        ("GET", "/api/guest/drops"),
        ("GET", "/api/guest/drops/d-00000000"),
        ("POST", "/api/guest/drops/d-00000000/promote"),
        ("POST", "/api/guest/drops/d-00000000/reject"),
        ("POST", "/api/guest/drops/d-00000000/restore"),
    ] {
        let r = raw_big(&fx, m, p).await;
        assert_eq!(r.status, 404, "{m} {p}");
        assert!(r.body.is_empty(), "{m} {p} has a body");
    }
}

#[tokio::test]
async fn promote_and_restore_are_behind_the_guest_gate_reject_and_the_reads_are_not() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let sha = drop_sha(1);
    let pbody = promote_body("notes", &sha, &[]);
    let origin = format!("http://{}", fx.addr);
    let cases: Vec<(&str, Headers, &str)> = vec![
        (
            "no Origin",
            vec![("X-Kb-Intent", "guest".into())],
            "guest-origin-refused",
        ),
        (
            "no intent",
            vec![("Origin", origin.clone())],
            "guest-intent-required",
        ),
        (
            "a token caller",
            vec![
                ("Origin", origin.clone()),
                ("X-Kb-Intent", "guest".into()),
                legacy(),
            ],
            "guest-token-refused",
        ),
    ];
    for (what, headers, urn) in &cases {
        let r = op(
            &fx,
            "POST",
            &format!("/api/guest/drops/{id}/promote"),
            headers,
            &pbody,
        )
        .await;
        assert_eq!(r.status, 403, "promote {what}: {}", r.body);
        assert!(
            r.body.contains(&format!("urn:kb:errors:{urn}")),
            "{}",
            r.body
        );
        let r = op(
            &fx,
            "POST",
            &format!("/api/guest/drops/{id}/restore"),
            headers,
            "{}",
        )
        .await;
        assert_eq!(r.status, 403, "restore {what}: {}", r.body);
    }
    assert!(!promoted_path(&fx, &id).exists(), "a refused promote wrote");
    assert!(acts_of(&fx, "drop-promoted").is_empty());
    // Reject is narrowing: no Origin, no intent, even a token caller.
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/reject"),
        &[legacy()],
        "{}",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    // A foreign Origin on reject is refused and writes nothing.
    let id2 = new_drop(&fx, &fx.good, 2).await;
    let art = format!("http://abc.artifacts.localhost:{}", fx.addr.port());
    for o in [art, "https://evil.example".to_string()] {
        let r = op(
            &fx,
            "POST",
            &format!("/api/guest/drops/{id2}/reject"),
            &[("Origin", o)],
            "{}",
        )
        .await;
        assert_eq!(r.status, 403, "{}", r.body);
    }
    assert_eq!(drop_state(&fx, &id2).await, "pending");
}

#[tokio::test]
async fn guest_text_and_the_body_appear_only_on_a_gated_read() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    for headers in [vec![], vec![legacy()]] {
        for path in [
            "/api/guest/drops".to_string(),
            format!("/api/guest/drops/{id}"),
        ] {
            let r = op(&fx, "GET", &path, &headers, "").await;
            assert_eq!(r.status, 200, "{}", r.body);
            for m in ["ZQTITLEMARK", "ZQNOTEMARK", "zqtagmark", "ZQBODYMARK"] {
                assert!(!r.body.contains(m), "{m} leaked on {path}: {}", r.body);
            }
        }
    }
    let r = op(&fx, "GET", &format!("/api/guest/drops/{id}"), &spa(&fx), "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["title"], "ZQTITLEMARK1");
    assert_eq!(v["note"], "ZQNOTEMARK1");
    assert_eq!(v["body"], drop_body(1));
    assert_eq!(v["text_included"], true);
    let r = op(&fx, "GET", "/api/guest/drops", &spa(&fx), "").await;
    assert!(r.body.contains("ZQTITLEMARK1"), "{}", r.body);
    assert_eq!(
        op(&fx, "GET", "/api/guest/drops/d-zzzzzzzz", &[], "")
            .await
            .status,
        404
    );
    assert_eq!(
        op(&fx, "GET", "/api/guest/drops/nope", &[], "")
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn promote_writes_one_corpus_file_with_the_exact_key_set_and_the_body_verbatim() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let sha = drop_sha(1);
    // A wrong hash is a 412 and writes nothing.
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/promote"),
        &spa(&fx),
        &promote_body("notes", &"0".repeat(64), &[]),
    )
    .await;
    assert_eq!(r.status, 412, "{}", r.body);
    assert!(r.body.contains("urn:kb:errors:drop-body-changed"));
    assert!(!promoted_path(&fx, &id).exists());
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/promote"),
        &spa(&fx),
        &promote_body("notes", &sha, &["review"]),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["kb"], "notes");
    let text = std::fs::read_to_string(promoted_path(&fx, &id)).unwrap();
    let rest = text.strip_prefix("---\n").expect("front matter");
    let (fm, below) = rest.split_once("\n---\n").expect("closing fence");
    let keys: BTreeSet<&str> = fm
        .lines()
        .filter(|l| !l.starts_with(' ') && !l.starts_with('-'))
        .filter_map(|l| l.split_once(':').map(|(k, _)| k.trim()))
        .collect();
    assert_eq!(
        keys,
        ["kb-capture-at", "kb-category", "kb-tags", "title"]
            .into_iter()
            .collect::<BTreeSet<_>>(),
        "front matter: {fm}"
    );
    assert!(fm.contains("guest-drop") && fm.contains("review"), "{fm}");
    assert_eq!(
        below.trim_start_matches('\n'),
        drop_body(1),
        "body verbatim"
    );
    // The body file is gone, the meta stays, one act, state promoted.
    assert!(!fx.paths.guest_drops_dir().join(format!("{id}.md")).exists());
    assert!(fx
        .paths
        .guest_drops_dir()
        .join(format!("{id}.json"))
        .exists());
    let a = acts_of(&fx, "drop-promoted");
    assert_eq!(a.len(), 1, "{a:?}");
    assert_eq!(a[0]["via"], "spa");
    assert_eq!(drop_state(&fx, &id).await, "promoted");
    // Idempotent: the same promote again is a 200 with no second act or file.
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/promote"),
        &spa(&fx),
        &promote_body("notes", &sha, &[]),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(acts_of(&fx, "drop-promoted").len(), 1);
    // Another kb for a promoted drop: a 409 and no file there.
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/promote"),
        &spa(&fx),
        &promote_body("notes2", &sha, &[]),
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(!fx.notes2_dir.join("capture").exists());
    // Reject of a promoted drop is refused.
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/reject"),
        &[],
        "{}",
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
}

#[tokio::test]
async fn promote_targets_exclude_the_memory_sessions_files_and_non_markdown_kbs() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let r = op(&fx, "GET", &format!("/api/guest/drops/{id}"), &[], "").await;
    let names: BTreeSet<String> = r.json()["promote_targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["kb"].as_str().unwrap().to_string())
        .collect();
    for bad in ["memory-x", "uploads", "htmlonly"] {
        assert!(!names.contains(bad), "{bad} offered: {names:?}");
    }
    assert!(names.contains("notes"), "{names:?}");
    let sha = drop_sha(1);
    for bad in ["memory-x", "uploads", "htmlonly", "nope", "scoped"] {
        let r = op(
            &fx,
            "POST",
            &format!("/api/guest/drops/{id}/promote"),
            &spa(&fx),
            &promote_body(bad, &sha, &[]),
        )
        .await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
        assert!(
            r.body.contains("urn:kb:errors:guest-promote-target"),
            "{bad}"
        );
    }
    assert_eq!(drop_state(&fx, &id).await, "pending");
    assert!(acts_of(&fx, "drop-promoted").is_empty());
}

#[tokio::test]
async fn reject_restore_promote_walk_the_state_machine_and_refuse_the_rest() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let base = format!("/api/guest/drops/{id}");
    // restore of a pending drop: 409
    let r = op(&fx, "POST", &format!("{base}/restore"), &spa(&fx), "{}").await;
    assert_eq!(r.status, 409, "{}", r.body);
    // a plain bearer reject is via api; the gated shape is via spa
    let r = op(
        &fx,
        "POST",
        &format!("{base}/reject"),
        &[legacy()],
        r#"{"reason":"too thin"}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(acts_of(&fx, "drop-rejected")[0]["via"], "api");
    let r = op(&fx, "GET", &base, &[], "").await;
    assert_eq!(r.json()["rejected_via_api"], true);
    assert_eq!(drop_state(&fx, &id).await, "rejected");
    // the guest sees the reason, never who decided
    let r = g(&fx, "/g/v1/drops", &fx.good).await;
    assert!(r.body.contains("too thin"), "{}", r.body);
    // reject twice: 409
    let r = op(&fx, "POST", &format!("{base}/reject"), &[], "{}").await;
    assert_eq!(r.status, 409, "{}", r.body);
    // restore, then promote
    let r = op(&fx, "POST", &format!("{base}/restore"), &spa(&fx), "{}").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(drop_state(&fx, &id).await, "pending");
    let r = op(
        &fx,
        "POST",
        &format!("{base}/promote"),
        &spa(&fx),
        &promote_body("pub", &drop_sha(1), &[]),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    // a purged body cannot be restored: 410
    let id2 = new_drop(&fx, &fx.good, 2).await;
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id2}/reject"),
        &[],
        "{}",
    )
    .await;
    assert_eq!(r.status, 200);
    std::fs::remove_file(fx.paths.guest_drops_dir().join(format!("{id2}.md"))).unwrap();
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id2}/restore"),
        &spa(&fx),
        "{}",
    )
    .await;
    assert_eq!(r.status, 410, "{}", r.body);
    // a withdrawn drop can be neither promoted nor rejected
    let id3 = new_drop(&fx, &fx.good, 3).await;
    let del = reqwest::Client::new()
        .delete(format!("http://{}/g/v1/drops/{id3}", fx.addr))
        .header("Host", GUEST_HOST)
        .header("Authorization", format!("Bearer {}", fx.good))
        .send()
        .await
        .unwrap();
    assert!(del.status().is_success(), "{}", del.status());
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id3}/reject"),
        &[],
        "{}",
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id3}/promote"),
        &spa(&fx),
        &promote_body("notes", &drop_sha(3), &[]),
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
}

#[tokio::test]
async fn the_list_filters_and_pages_newest_first_with_no_gap_or_repeat() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let mut ids = Vec::new();
    for n in 0..5 {
        ids.push(new_drop(&fx, if n % 2 == 0 { &fx.good } else { &fx.other }, n).await);
    }
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{}/reject", ids[0]),
        &[],
        "{}",
    )
    .await;
    assert_eq!(r.status, 200);
    let mut seen = Vec::new();
    let mut cursor = String::new();
    for _ in 0..10 {
        let q = format!("/api/guest/drops?limit=2{cursor}");
        let r = op(&fx, "GET", &q, &[], "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        let v = r.json();
        for d in v["drops"].as_array().unwrap() {
            seen.push(d["id"].as_str().unwrap().to_string());
        }
        match v["next_cursor"].as_str() {
            Some(c) => cursor = format!("&cursor={c}"),
            None => break,
        }
    }
    let mut want = ids.clone();
    want.sort();
    let mut got = seen.clone();
    got.sort();
    assert_eq!(got, want, "every drop exactly once: {seen:?}");
    let r = op(&fx, "GET", "/api/guest/drops?state=rejected", &[], "").await;
    assert_eq!(r.json()["drops"].as_array().unwrap().len(), 1);
    let r = op(
        &fx,
        "GET",
        &format!("/api/guest/drops?grant={}", fx.other_id),
        &[],
        "",
    )
    .await;
    assert_eq!(r.json()["drops"].as_array().unwrap().len(), 2);
    for bad in [
        "?state=bogus",
        "?limit=0",
        "?limit=101",
        "?grant=zz",
        "?cursor=junk",
        "?state=pending&state=pending",
        "?nope=1",
    ] {
        let r = op(&fx, "GET", &format!("/api/guest/drops{bad}"), &[], "").await;
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
}

#[tokio::test]
async fn a_pending_drop_of_a_revoked_grant_is_flagged_and_still_decidable() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let mut rec = fx.good_rec.clone();
    rec.revoked = true;
    reader_tokens::write_record(&fx.tokens_dir, &rec).unwrap();
    let mut state = String::new();
    for _ in 0..40 {
        let r = op(&fx, "GET", &format!("/api/guest/drops/{id}"), &[], "").await;
        state = r.json()["grant_state"].as_str().unwrap_or("").to_string();
        if state == "revoked" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(state, "revoked");
    assert_eq!(drop_state(&fx, &id).await, "pending");
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/reject"),
        &[],
        "{}",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
}

#[tokio::test]
async fn a_stored_body_the_gate_refuses_is_a_409_and_writes_nothing() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let bad = "# t\n\n[x](/api/reindex)\n";
    let dir = fx.paths.guest_drops_dir();
    std::fs::write(dir.join(format!("{id}.md")), bad).unwrap();
    let mut meta: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{id}.json"))).unwrap())
            .unwrap();
    meta["sha256"] = sha_of(bad).into();
    meta["bytes"] = (bad.len() as u64).into();
    std::fs::write(dir.join(format!("{id}.json")), meta.to_string()).unwrap();
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/promote"),
        &spa(&fx),
        &promote_body("notes", &sha_of(bad), &[]),
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(
        r.body.contains("urn:kb:errors:drop-body-refused"),
        "{}",
        r.body
    );
    assert!(!promoted_path(&fx, &id).exists());
    assert!(acts_of(&fx, "drop-promoted").is_empty());
}

#[tokio::test]
async fn a_promote_the_ledger_refuses_is_a_503_and_the_retry_repairs_it() {
    use std::os::unix::fs::PermissionsExt;
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let ledger = fx.paths.guest_acts_dir().join("acts.jsonl");
    let orig = std::fs::metadata(&ledger).unwrap().permissions();
    std::fs::set_permissions(&ledger, std::fs::Permissions::from_mode(0o444)).unwrap();
    if std::fs::OpenOptions::new()
        .append(true)
        .open(&ledger)
        .is_ok()
    {
        std::fs::set_permissions(&ledger, orig).unwrap();
        return; // running as root: the ledger cannot be made unwritable
    }
    let sha = drop_sha(1);
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/promote"),
        &spa(&fx),
        &promote_body("notes", &sha, &[]),
    )
    .await;
    assert_eq!(r.status, 503, "{}", r.body);
    std::fs::set_permissions(&ledger, orig).unwrap();
    // Crash-after-step-1 shape: the file is there, no act; the retry repairs.
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/promote"),
        &spa(&fx),
        &promote_body("notes", &sha, &[]),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(acts_of(&fx, "drop-promoted").len(), 1);
    assert!(promoted_path(&fx, &id).exists());
    assert!(!fx.paths.guest_drops_dir().join(format!("{id}.md")).exists());
}

#[tokio::test]
async fn guest_text_is_in_no_act_log_file_or_problem_body() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let sha = drop_sha(1);
    let mut bodies = Vec::new();
    for (path, b) in [
        (
            format!("/api/guest/drops/{id}/promote"),
            promote_body("nope", &sha, &[]),
        ),
        (
            format!("/api/guest/drops/{id}/promote"),
            promote_body("notes", &"0".repeat(64), &[]),
        ),
        (
            format!("/api/guest/drops/{id}/promote"),
            promote_body("notes", &sha, &[]),
        ),
        (format!("/api/guest/drops/{id}/reject"), "{}".to_string()),
    ] {
        bodies.push(op(&fx, "POST", &path, &spa(&fx), &b).await.body);
    }
    for m in ["ZQTITLEMARK", "ZQNOTEMARK", "zqtagmark", "ZQBODYMARK"] {
        for b in &bodies {
            assert!(!b.contains(m), "{m} in a problem or receipt: {b}");
        }
        for dir in [fx.paths.guest_acts_dir(), fx.paths.guest_access_dir()] {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let t = std::fs::read_to_string(e.path()).unwrap_or_default();
                assert!(!t.contains(m), "{m} in {:?}", e.path());
            }
        }
    }
    let file = promoted_path(&fx, &id);
    assert!(file.exists());
    assert!(!file.file_name().unwrap().to_string_lossy().contains("ZQ"));
}

// ------------------------------------------------- GAPI2R: the review round ----

fn corpus_file_name(id: &str) -> String {
    format!("guest-drop-{id}.md")
}

async fn do_promote(fx: &Fx, id: &str, kb: &str, sha: &str) -> R {
    op(
        fx,
        "POST",
        &format!("/api/guest/drops/{id}/promote"),
        &spa(fx),
        &promote_body(kb, sha, &[]),
    )
    .await
}

async fn guest_withdraw(fx: &Fx, token: &str, id: &str) -> u16 {
    reqwest::Client::new()
        .delete(format!("http://{}/g/v1/drops/{id}", fx.addr))
        .header("Host", GUEST_HOST)
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

/// P1. Property: a drop whose text an unfinished promote left in a corpus
/// cannot be ended (reject, the guest's withdraw) and cannot be promoted into
/// another corpus, in ANY configured corpus (`uploads` is not a promote target
/// but is configured); the drop's page names the file. Remove the
/// `unfinished_promote` call in `move_blocking` and the first reject is 200.
#[tokio::test]
async fn an_unfinished_promote_file_blocks_reject_withdraw_and_an_other_corpus_promote_until_it_is_gone(
) {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let sha = drop_sha(1);
    let stray = promoted_path(&fx, &id);
    std::fs::create_dir_all(stray.parent().unwrap()).unwrap();
    std::fs::write(&stray, "left by a promote that did not finish\n").unwrap();

    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/reject"),
        &[],
        "{}",
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("urn:kb:errors:guest-promote-partial"));
    assert!(
        r.body.contains("notes") && r.body.contains(&corpus_file_name(&id)),
        "the answer names kb and file: {}",
        r.body
    );
    assert_eq!(drop_state(&fx, &id).await, "pending");
    // the guest's own withdraw: unavailable, and told nothing about the corpus
    let status = {
        let resp = reqwest::Client::new()
            .delete(format!("http://{}/g/v1/drops/{id}", fx.addr))
            .header("Host", GUEST_HOST)
            .header("Authorization", format!("Bearer {}", fx.good))
            .send()
            .await
            .unwrap();
        let s = resp.status().as_u16();
        let t = resp.text().await.unwrap();
        assert!(!t.contains("notes") && !t.contains("guest-drop-"), "{t}");
        s
    };
    assert_eq!(status, 503);
    assert_eq!(drop_state(&fx, &id).await, "pending");
    // another corpus: refused while the file is in `notes`
    let r = do_promote(&fx, &id, "notes2", &sha).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("urn:kb:errors:guest-promote-partial"));
    assert!(!fx.notes2_dir.join("capture").exists());
    // the drop's page says where the text is
    let r = op(&fx, "GET", &format!("/api/guest/drops/{id}"), &[], "").await;
    let v = r.json();
    assert_eq!(v["unfinished_promote"]["kb"], "notes", "{v}");
    assert_eq!(
        v["unfinished_promote"]["rel"],
        format!("capture/{}", corpus_file_name(&id))
    );
    // a drop with no such file has no such key
    let id_clean = new_drop(&fx, &fx.good, 2).await;
    let v = op(&fx, "GET", &format!("/api/guest/drops/{id_clean}"), &[], "")
        .await
        .json();
    assert!(v.get("unfinished_promote").is_none(), "{v}");
    // the file is deleted by hand: the reject is then allowed
    std::fs::remove_file(&stray).unwrap();
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/reject"),
        &[],
        "{}",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // The file may be in a corpus that is NOT a promote target today.
    let id3 = new_drop(&fx, &fx.good, 3).await;
    let uploads = fx.notes_dir.parent().unwrap().join("uploads-src/capture");
    std::fs::create_dir_all(&uploads).unwrap();
    std::fs::write(uploads.join(corpus_file_name(&id3)), "x\n").unwrap();
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id3}/reject"),
        &[],
        "{}",
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("uploads"), "{}", r.body);
}

/// P1 + P5 on the real failure: the ledger refuses the act after the file was
/// written. The file is there at the 503, a reject and a withdraw are refused,
/// the retry finishes with one act and one file, and no answer names a path.
/// Delete the reject check and the middle step is 200. Printed and returned
/// early when the process can write through the permission (root).
#[tokio::test]
async fn a_promote_the_ledger_refused_leaves_its_file_and_blocks_a_reject_until_the_retry() {
    use std::os::unix::fs::PermissionsExt;
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let ledger = fx.paths.guest_acts_dir().join("acts.jsonl");
    let orig = std::fs::metadata(&ledger).unwrap().permissions();
    std::fs::set_permissions(&ledger, std::fs::Permissions::from_mode(0o444)).unwrap();
    if std::fs::OpenOptions::new()
        .append(true)
        .open(&ledger)
        .is_ok()
    {
        std::fs::set_permissions(&ledger, orig).unwrap();
        eprintln!("SKIPPED: the process can write through a read-only ledger (root)");
        return;
    }
    let sha = drop_sha(1);
    let r = do_promote(&fx, &id, "notes", &sha).await;
    assert_eq!(r.status, 503, "{}", r.body);
    let root = fx
        .notes_dir
        .parent()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(!r.body.contains(&root), "a path in a 503: {}", r.body);
    assert!(promoted_path(&fx, &id).exists(), "the file is the evidence");
    std::fs::set_permissions(&ledger, orig).unwrap();
    // the file exists and no act does: the drop cannot be ended
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{id}/reject"),
        &[],
        "{}",
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains(&corpus_file_name(&id)), "{}", r.body);
    assert_eq!(guest_withdraw(&fx, &fx.good, &id).await, 503);
    // the retry finishes the promote: one act, one file
    let r = do_promote(&fx, &id, "notes", &sha).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(acts_of(&fx, "drop-promoted").len(), 1);
    assert!(promoted_path(&fx, &id).exists());
    assert_eq!(drop_state(&fx, &id).await, "promoted");
}

/// P5. Property: the 503 of a drop route says a fixed sentence, never the
/// error (which carries daemon paths). Put `{why}` back in the sentence and the
/// ledger's own error (it names its directory) is in the body.
#[tokio::test]
async fn a_503_of_a_drop_route_names_no_filesystem_path() {
    let fx = boot(Opts {
        drops: true,
        break_acts_ledger: true,
        ..Opts::default()
    })
    .await;
    let root = fx
        .notes_dir
        .parent()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    for (m, p, h) in [
        ("GET", "/api/guest/drops", vec![]),
        ("GET", "/api/guest/drops/d-00000000", vec![]),
        ("POST", "/api/guest/drops/d-00000000/reject", vec![]),
        ("POST", "/api/guest/drops/d-00000000/restore", spa(&fx)),
    ] {
        let r = op(&fx, m, p, &h, "{}").await;
        assert_eq!(r.status, 503, "{m} {p}: {}", r.body);
        assert!(!r.body.contains(&root), "{m} {p} names a path: {}", r.body);
        assert!(r.body.contains("could not be read"), "{}", r.body);
    }
    let r = do_promote(&fx, "d-00000000", "notes", &"0".repeat(64)).await;
    assert_eq!(r.status, 503, "{}", r.body);
    assert!(!r.body.contains(&root), "{}", r.body);
}

/// P4. `readable_by` names the boundaries whose ceiling contains the kb:
/// `notes` guest only, `notes2` reader only, `pub` both, `other` none. Swap
/// the two pushes or drop one and a row differs.
#[tokio::test]
async fn readable_by_lists_reader_and_guest_exactly_for_the_corpora_inside_those_ceilings() {
    let fx = boot(Opts {
        drops: true,
        reader: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let v = op(&fx, "GET", &format!("/api/guest/drops/{id}"), &[], "")
        .await
        .json();
    let by: BTreeMap<String, Vec<String>> = v["promote_targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["kb"].as_str().unwrap().to_string(),
                t["readable_by"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap().to_string())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(by["notes"], vec!["guest"], "{by:?}");
    assert_eq!(by["notes2"], vec!["reader"], "{by:?}");
    assert_eq!(by["pub"], vec!["reader", "guest"], "{by:?}");
    assert!(by["other"].is_empty(), "{by:?}");
}

/// P4. One `guest.updated` per reject, restore and promote; none per GET.
/// Emit twice in `move_blocking` or promote and the counts are 2.
#[tokio::test]
async fn guest_updated_fires_once_per_reject_restore_and_promote_and_never_for_a_get() {
    use futures::StreamExt;
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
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
    let new_frames = |buf: &std::sync::Mutex<String>| -> Vec<Value> {
        frames_of(&buf.lock().unwrap())
            .into_iter()
            .filter(|f| f["payload"]["seq"].as_u64().unwrap_or(0) > baseline)
            .collect()
    };
    for path in [
        "/api/guest/drops".to_string(),
        format!("/api/guest/drops/{id}"),
    ] {
        assert_eq!(op(&fx, "GET", &path, &spa(&fx), "").await.status, 200);
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        new_frames(&buf).is_empty(),
        "a GET emitted: {}",
        buf.lock().unwrap()
    );

    let base = format!("/api/guest/drops/{id}");
    assert_eq!(
        op(&fx, "POST", &format!("{base}/reject"), &[], "{}")
            .await
            .status,
        200
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    let f = new_frames(&buf);
    assert_eq!(f.len(), 1, "one frame per reject: {f:?}");
    assert_eq!(f[0]["payload"]["kind"], "drop-rejected");
    assert_eq!(
        op(&fx, "POST", &format!("{base}/restore"), &spa(&fx), "{}")
            .await
            .status,
        200
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    let f = new_frames(&buf);
    assert_eq!(f.len(), 2, "one frame per restore: {f:?}");
    assert_eq!(f[1]["payload"]["kind"], "drop-restored");
    assert_eq!(
        do_promote(&fx, &id, "notes", &drop_sha(1)).await.status,
        200
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    let f = new_frames(&buf);
    assert_eq!(f.len(), 3, "one frame per promote: {f:?}");
    assert_eq!(f[2]["payload"]["kind"], "drop-promoted");
    // a refused or repeated call emits nothing
    let _ = op(&fx, "POST", &format!("{base}/reject"), &[], "{}").await;
    let _ = do_promote(&fx, &id, "notes", &drop_sha(1)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(new_frames(&buf).len(), 3);
    sse.abort();
}

/// P4. A client that stops waiting (short timeouts) leaves only states a retry
/// can repair: promoted <=> file <=> act <=> body gone; rejected <=> one act.
/// Take `in_own_task` out of `promote` or `decide` and a hang-up in the middle
/// can leave the file without its act (checked after a quiet second).
#[tokio::test]
async fn a_client_that_stops_waiting_leaves_promote_reject_and_restore_finished_or_untouched() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let short = |ms: u64| {
        reqwest::Client::builder()
            .timeout(Duration::from_millis(ms))
            .build()
            .unwrap()
    };
    let mut promotes = Vec::new();
    for (n, ms) in [1u64, 3, 8, 15, 30].into_iter().enumerate() {
        let id = new_drop(&fx, &fx.good, n).await;
        let _ = short(ms)
            .post(format!("http://{}/api/guest/drops/{id}/promote", fx.addr))
            .header("Origin", format!("http://{}", fx.addr))
            .header("X-Kb-Intent", "guest")
            .body(promote_body("notes", &drop_sha(n), &[]))
            .send()
            .await;
        promotes.push(id);
    }
    let mut rejects = Vec::new();
    for (n, ms) in [1u64, 3, 8, 15, 30].into_iter().enumerate() {
        let id = new_drop(&fx, &fx.other, 10 + n).await;
        let _ = short(ms)
            .post(format!("http://{}/api/guest/drops/{id}/reject", fx.addr))
            .body("{}")
            .send()
            .await;
        rejects.push(id);
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    for (n, id) in promotes.iter().enumerate() {
        let file = promoted_path(&fx, id).exists();
        let act = acts_of(&fx, "drop-promoted")
            .iter()
            .any(|a| a["drop"] == id.as_str());
        let body_gone = !fx.paths.guest_drops_dir().join(format!("{id}.md")).exists();
        let state = drop_state(&fx, id).await;
        assert_eq!(file, act, "{id}: file {file} act {act}");
        assert_eq!(act, body_gone, "{id}: act {act} body gone {body_gone}");
        assert_eq!(act, state == "promoted", "{id}: {state}");
        // whatever happened, the retry ends in 200 with ONE act and one file
        let r = do_promote(&fx, id, "notes", &drop_sha(n)).await;
        assert_eq!(r.status, 200, "{id}: {}", r.body);
    }
    assert_eq!(acts_of(&fx, "drop-promoted").len(), promotes.len());
    for id in &rejects {
        let n = acts_of(&fx, "drop-rejected")
            .iter()
            .filter(|a| a["drop"] == id.as_str())
            .count();
        let state = drop_state(&fx, id).await;
        assert_eq!(n == 1, state == "rejected", "{id}: {n} acts, {state}");
        assert!(n <= 1);
        // a hung-up restore is finished or untouched too
        let _ = short(2)
            .post(format!("http://{}/api/guest/drops/{id}/restore", fx.addr))
            .header("Origin", format!("http://{}", fx.addr))
            .header("X-Kb-Intent", "guest")
            .body("{}")
            .send()
            .await;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    for id in &rejects {
        let rejected = acts_of(&fx, "drop-rejected")
            .iter()
            .filter(|a| a["drop"] == id.as_str())
            .count();
        let restored = acts_of(&fx, "drop-restored")
            .iter()
            .filter(|a| a["drop"] == id.as_str())
            .count();
        let state = drop_state(&fx, id).await;
        assert!(restored <= rejected, "{id}");
        assert_eq!(state == "pending", restored == rejected, "{id}: {state}");
    }
}

/// P4. A promoted drop is ordinary corpus text: the operator's search finds it
/// and a guest search finds it only in a corpus inside the guest ceiling
/// (`notes2` is in the token's list but not in the ceiling). Promote into a
/// corpus the ceiling lacks, then widen nothing: the guest answer is a refusal.
#[tokio::test]
async fn a_promoted_drop_is_found_by_the_operator_and_by_a_guest_only_inside_the_ceiling() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let a = new_drop(&fx, &fx.good, 1).await;
    let b = new_drop(&fx, &fx.good, 2).await;
    let r = do_promote(&fx, &a, "notes", &drop_sha(1)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = do_promote(&fx, &b, "notes2", &drop_sha(2)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let operator_finds = |kb: &'static str, id: String| {
        let addr = fx.addr;
        async move {
            for _ in 0..60 {
                let v: Value = reqwest::Client::new()
                    .get(format!(
                        "http://{addr}/api/search?q=ZQBODYMARK&mode=keyword&kb={kb}&limit=20"
                    ))
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap_or(Value::Null);
                if v.to_string().contains(&corpus_file_name(&id)) {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            false
        }
    };
    assert!(operator_finds("notes", a.clone()).await, "operator search");
    assert!(operator_finds("notes2", b.clone()).await, "operator search");
    let r = g(&fx, "/g/v1/search?kb=notes&q=ZQBODYMARK", &fx.good).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(
        r.body.contains(&corpus_file_name(&a)),
        "a guest finds it inside the ceiling: {}",
        r.body
    );
    let r = g(&fx, "/g/v1/search?kb=notes2&q=ZQBODYMARK", &fx.good).await;
    assert_ne!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains(&corpus_file_name(&b)), "{}", r.body);
}

/// P4. The guest sees the operator's reason and never who decided or by which
/// route: no `by`/`via` key anywhere in `GET /g/v1/drops`, and the operator's
/// identity (`carol`) is not in the body.
#[tokio::test]
async fn the_guests_drop_list_never_carries_who_decided_or_via() {
    fn keys(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                for (k, x) in m {
                    out.push(k.clone());
                    keys(x, out);
                }
            }
            Value::Array(a) => a.iter().for_each(|x| keys(x, out)),
            _ => {}
        }
    }
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let a = new_drop(&fx, &fx.good, 1).await;
    let b = new_drop(&fx, &fx.good, 2).await;
    let r = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{a}/reject"),
        &spa(&fx),
        r#"{"reason":"too thin"}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(do_promote(&fx, &b, "notes", &drop_sha(2)).await.status, 200);
    let r = g(&fx, "/g/v1/drops", &fx.good).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("too thin"));
    assert!(!r.body.contains("carol"), "{}", r.body);
    let mut ks = Vec::new();
    keys(&serde_json::from_str::<Value>(&r.body).unwrap(), &mut ks);
    for bad in ["by", "via", "decided_by", "rejected_via_api"] {
        assert!(!ks.iter().any(|k| k == bad), "{bad} in {ks:?}");
    }
}

/// Where the daemon's own log lines go in this binary.
#[derive(Clone)]
struct Capture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

struct CaptureWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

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

/// The ONE global subscriber of this test binary; call it BEFORE `boot`.
fn captured_logs() -> &'static Capture {
    static CAP: std::sync::OnceLock<Capture> = std::sync::OnceLock::new();
    CAP.get_or_init(|| {
        let cap = Capture(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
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

/// P4. No drop title, note, tag or body text is in the daemon's log after the
/// operator's calls (refused ones included). Log the body in a handler and the
/// marker is in the capture.
#[tokio::test]
async fn guest_text_is_in_no_daemon_log_line() {
    let cap = captured_logs();
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let a = new_drop(&fx, &fx.good, 1).await;
    let b = new_drop(&fx, &fx.good, 2).await;
    let sha = drop_sha(1);
    let _ = do_promote(&fx, &a, "nope", &sha).await;
    let _ = do_promote(&fx, &a, "notes", &"0".repeat(64)).await;
    let _ = do_promote(&fx, &a, "notes", &sha).await;
    let _ = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{b}/reject"),
        &[],
        "{}",
    )
    .await;
    let _ = op(
        &fx,
        "POST",
        &format!("/api/guest/drops/{b}/restore"),
        &spa(&fx),
        "{}",
    )
    .await;
    let _ = op(&fx, "GET", &format!("/api/guest/drops/{b}"), &spa(&fx), "").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let log = String::from_utf8_lossy(&cap.0.lock().unwrap()).into_owned();
    for m in ["ZQTITLEMARK", "ZQNOTEMARK", "zqtagmark", "ZQBODYMARK"] {
        assert!(!log.contains(m), "{m} in the daemon log");
    }
}

/// P4. The promoted file is the body BYTE FOR BYTE, leading newlines included
/// (the earlier test trimmed them away). Strip or add a newline in
/// `compose_promoted`/`capture` and the comparison fails.
#[tokio::test]
async fn the_promoted_file_holds_the_body_byte_for_byte_with_its_leading_newlines() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let body = "\n\nlead text ZQBODYMARK\n\n\n  indented\n";
    let (s, v) = file_drop(&fx, &fx.good, "?title=Lead", body).await;
    assert_eq!(s, 201, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let r = do_promote(&fx, &id, "notes", &sha_of(body)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let text = std::fs::read_to_string(promoted_path(&fx, &id)).unwrap();
    let rest = text.strip_prefix("---\n").expect("front matter");
    let (_, below) = rest.split_once("\n---\n").expect("closing fence");
    assert_eq!(below, body);
}

/// P4. Two promotes at once: one act, one file, two 200 (the second is the
/// recorded answer). Without `drops_lock` both write an act.
#[tokio::test]
async fn two_promotes_at_once_write_one_file_and_one_act_and_both_answer_200() {
    let fx = boot(Opts {
        drops: true,
        ..Opts::default()
    })
    .await;
    store_recorded(&fx).await;
    let id = new_drop(&fx, &fx.good, 1).await;
    let sha = drop_sha(1);
    let (a, b) = tokio::join!(
        do_promote(&fx, &id, "notes", &sha),
        do_promote(&fx, &id, "notes", &sha)
    );
    assert_eq!((a.status, b.status), (200, 200), "{} / {}", a.body, b.body);
    assert_eq!(a.json()["rel"], b.json()["rel"]);
    assert_eq!(acts_of(&fx, "drop-promoted").len(), 1);
    let files: Vec<_> = std::fs::read_dir(fx.notes_dir.join("capture"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(files.len(), 1);
}
