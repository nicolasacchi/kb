//! SEC-02 — the `Host` guard as it is LAYERED IN THE REAL ROUTER.
//!
//! WHY a separate file instead of more cases in `middleware.rs`'s unit
//! tests: those drive a hand-built five-line `guarded_api()` whose comment
//! only RESTATES the production layer order ("Same order as build_router").
//! A comment is not a test. Two regressions stayed green under that
//! harness, and both are invisible to a miniature:
//!
//!   1. deleting the `.route_layer(from_fn_with_state(..., host_guard))` on
//!      `capture_share` in `router.rs` — `POST /capture` is a corpus WRITE
//!      mounted OUTSIDE the `/api` nest, so nothing else guards it;
//!   2. moving the `/api` nest's guard UNDER `auth_bearer` — auth has
//!      already granted operator authority to the rebound request by then,
//!      so the guard is moot on the very requests it exists for.
//!
//! This file boots the REAL `build_router` (via the crate's standard
//! in-process `serve_on_random_port_with_paths` harness, the same one
//! `end_to_end.rs` uses) and speaks raw HTTP/1.1 over a TCP socket so the
//! `Host` header is whatever the attacker chose — `reqwest` derives `Host`
//! from the URL, which is precisely the value under attack. The `raw_get`
//! idiom is copied from `end_to_end.rs::raw_get`.
//!
//! Every request here originates from a LOOPBACK peer (the test harness
//! connects to 127.0.0.1), which is precisely the rebinding victim
//! `host_gate_applies` describes: the gate applies unconditionally for a
//! loopback peer, so nothing has to be configured for these to bite.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ServerSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::BTreeMap;

/// A token written into the fixture's token file. Used only to make
/// `auth_bearer` NOT admit a forged-XFF request on its own, so a request
/// that reaches the guard proves the guard ran FIRST (see
/// `guard_precedes_auth_on_api`).
const FIXTURE_TOKEN: &str = "test-token-fixture-deadbeef";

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

/// A one-kb corpus in a tempdir. Boot serves the real router on a random
/// port; the returned TempDir must be held alive by the caller for the
/// daemon's lifetime.
async fn boot(with_token: bool) -> (tempfile::TempDir, std::net::SocketAddr) {
    boot_with(with_token, ServerSection::default(), None).await
}

async fn boot_with(
    with_token: bool,
    server: ServerSection,
    spa_dist: Option<std::path::PathBuf>,
) -> (tempfile::TempDir, std::net::SocketAddr) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();

    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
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
        ..Default::default()
    };

    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    if with_token {
        std::fs::create_dir_all(&paths.config).unwrap();
        std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    }
    let (addr, _task) = kb_server::serve_on_random_port_with_paths_and_spa(cfg, paths, spa_dist)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr)
}

/// One raw HTTP/1.1 exchange with an ATTACKER-CHOSEN `Host` and,
/// optionally, a forged `X-Forwarded-For`. Returns (status, raw response).
///
/// Raw sockets rather than `reqwest` because `reqwest` overwrites `Host`
/// with the URL authority — the one header the rebinding attacker does
/// NOT control is the one under test here.
async fn raw(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    host: &str,
    xff: Option<&str>,
) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n");
    if let Some(xff) = xff {
        req.push_str(&format!("X-Forwarded-For: {xff}\r\n"));
    }
    req.push_str("Content-Length: 0\r\nConnection: close\r\n\r\n");
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let resp = String::from_utf8_lossy(&buf).into_owned();
    let status: u16 = resp
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, resp)
}

fn assert_host_refused(status: u16, resp: &str, what: &str) {
    assert_eq!(
        status, 403,
        "{what} must be REFUSED by the guard, got: {resp}"
    );
    assert!(
        resp.contains(kb_server::middleware::ERR_HOST_REFUSED),
        "{what} must carry the host-refused urn (so the operator can \
         self-diagnose from `[server] hostnames`), got: {resp}"
    );
}

/// PIN (a) — a rebound `Host` is refused on `/api` through the REAL
/// router. Regression caught: dropping the `host_guard` layer from the
/// `/api` nest in `router.rs` (the miniature in `middleware.rs` keeps
/// passing because it has its own copy of the layer).
#[tokio::test]
async fn rebound_host_refused_on_api_through_real_router() {
    let (_tmp, addr) = boot(false).await;
    for path in ["/api/identity", "/api/kbs", "/api/kb/smoke/docs"] {
        let (status, resp) = raw(addr, "GET", path, "attacker.example:4000", None).await;
        assert_host_refused(status, &resp, &format!("GET {path} on a rebound Host"));
    }
}

/// PIN (a′) — the guard on `/api` decides BEFORE `auth_bearer`, not
/// after. The forged `X-Forwarded-For` makes the peer look non-loopback
/// to `auth_bearer`, which (with a token configured) would answer 401 on
/// its own. A 403 host-refused body therefore proves the guard ran first;
/// a 401 would mean the `/api` nest's guard had been moved UNDER
/// `auth_bearer`, where it decides only after authority has been granted —
/// the exact layering regression SEC-02's ordering comment forbids.
///
/// Also pins that a forged XFF cannot switch the guard OFF (the peer is
/// a real loopback peer, so `host_gate_applies` is true regardless): a
/// pass-through here would be a full rebinding bypass.
#[tokio::test]
async fn guard_precedes_auth_on_api_through_real_router() {
    let (_tmp, addr) = boot(true).await;
    let (status, resp) = raw(
        addr,
        "GET",
        "/api/identity",
        "attacker.example:4000",
        Some("8.8.8.8"),
    )
    .await;
    assert_host_refused(
        status,
        &resp,
        "GET /api/identity, rebound Host + forged XFF (must be the GUARD's 403, not auth's 401)",
    );
}

/// PIN (b) — a rebound `Host` is refused on `POST /capture` through the
/// REAL router. Regression caught: deleting the `.route_layer(...,
/// host_guard)` on `capture_share` in `router.rs`. `/capture` sits
/// OUTSIDE the `/api` nest by design (the Web Share Target action), so
/// with that `route_layer` gone the only thing in front of a corpus WRITE
/// is `auth_bearer` — which hands operator authority to any loopback
/// peer, i.e. to the rebound page. This is the assertion that fails when
/// it is deleted: the request reaches the handler instead of 403ing.
#[tokio::test]
async fn rebound_host_refused_on_capture_through_real_router() {
    let (_tmp, addr) = boot(false).await;
    let (status, resp) = raw(addr, "POST", "/capture", "attacker.example:4000", None).await;
    assert_host_refused(
        status,
        &resp,
        "POST /capture on a rebound Host (a corpus WRITE must never be \
         reachable from a rebound page)",
    );
}

/// PIN (b′) — same route, with a token configured and a forged XFF, so a
/// 401 from `auth_bearer` would be the tell that the guard on
/// `capture_share` is layered UNDER auth (or absent and auth is the only
/// thing left). 403 host-refused pins guard-before-auth on this route too.
#[tokio::test]
async fn guard_precedes_auth_on_capture_through_real_router() {
    let (_tmp, addr) = boot(true).await;
    let (status, resp) = raw(
        addr,
        "POST",
        "/capture",
        "attacker.example:4000",
        Some("8.8.8.8"),
    )
    .await;
    assert_host_refused(
        status,
        &resp,
        "POST /capture, rebound Host + forged XFF (must be the GUARD's 403, not auth's 401)",
    );
}

/// PIN (c) — a legitimate loopback request still succeeds through the
/// REAL router. Guards the other direction: the guard is not a blanket
/// 403 (a daemon that refuses `Host: localhost` is a daemon nobody can
/// use). Runs with the SAME token fixture as the guard-precedes tests,
/// proving the guard refuses only the rebound name and not loopback.
#[tokio::test]
async fn loopback_host_still_works_through_real_router() {
    let (_tmp, addr) = boot(true).await;
    let (status, resp) = raw(
        addr,
        "GET",
        "/api/identity",
        &format!("127.0.0.1:{}", addr.port()),
        None,
    )
    .await;
    assert_eq!(status, 200, "loopback Host must still be served: {resp}");

    let (status, resp) = raw(addr, "GET", "/api/kbs", "localhost", None).await;
    assert_eq!(status, 200, "Host: localhost must still be served: {resp}");
}

/// PIN (c′) — the share-target WRITE still works for a loopback caller
/// through the REAL router, so the `capture_share` `route_layer` pair is
/// load-bearing in both directions: (b) refuses the rebound name, this
/// admits the real one. A guard that refused everything would pass (b)
/// and fail here.
#[tokio::test]
async fn loopback_capture_share_target_still_works_through_real_router() {
    let (tmp, addr) = boot(false).await;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let form = reqwest::multipart::Form::new()
        .text("title", "Shared Note")
        .part(
            "files",
            reqwest::multipart::Part::text("# Shared Note\n\nbody text\n").file_name("shared.md"),
        );
    let resp = client
        .post(format!("http://{addr}/capture"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status().as_u16(),
        303,
        "loopback share-target capture must still succeed: {:?}",
        resp.text().await
    );
    assert!(
        tmp.path().join("corpus/capture").exists(),
        "the file must actually have landed in the corpus"
    );
}

/// Script in an artifact page can send a "simple" POST (no body, multipart
/// or `text/plain`) to the daemon without a CORS preflight. The `Host` is
/// the real loopback one and the peer is loopback, so the `Origin` is the
/// only thing that tells it from the SPA: it must be refused on every
/// mutation, before any handler runs.
#[tokio::test]
async fn an_artifact_origin_cannot_mutate_through_real_router() {
    let (tmp, addr) = boot(false).await;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let post = |path: &str, origin: &str| {
        client
            .post(format!("http://{addr}{path}"))
            .header("Origin", origin)
    };
    let form = || {
        reqwest::multipart::Form::new().part(
            "files",
            reqwest::multipart::Part::text("# Planted\n\nbody\n").file_name("planted.md"),
        )
    };
    let start = r#"{"kind":"start","harness":"claude","cwd":"/","prompt":"x"}"#;
    let captured = tmp.path().join("corpus/capture");

    let artifact = "http://0123456789ab.artifacts.localhost:4000";
    for (what, req) in [
        ("shutdown", post("/api/shutdown", artifact)),
        (
            "history purge",
            post("/api/kb/smoke/history/purge", artifact),
        ),
        (
            "capture",
            post("/api/kb/smoke/capture", artifact).multipart(form()),
        ),
        ("share target", post("/capture", artifact).multipart(form())),
        (
            "dispatch",
            post("/api/dispatch", artifact)
                .header("Content-Type", "text/plain")
                .body(start),
        ),
    ] {
        let resp = req.send().await.unwrap();
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap();
        assert_eq!(status, 403, "{what}: {body}");
        assert!(
            body.contains(kb_server::middleware::ERR_ORIGIN_REFUSED),
            "{what} must carry the origin-refused urn: {body}"
        );
    }
    assert!(!captured.exists(), "a refused capture must write nothing");

    // The same requests from the SPA's own origin reach their handlers.
    let parent = "http://localhost:4000";
    let resp = post("/api/kb/smoke/history/purge", parent)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "purge from the parent origin");
    let resp = post("/api/kb/smoke/capture", parent)
        .multipart(form())
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status().as_u16(),
        201,
        "capture from the parent origin"
    );
    assert!(captured.exists(), "an admitted capture lands in the corpus");
    // `[dispatch]` is off here, so its handler answers 404: past the check.
    let resp = post("/api/dispatch", parent)
        .header("Content-Type", "text/plain")
        .body(start)
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status().as_u16(),
        404,
        "dispatch from the parent origin"
    );
}

/// A1-4 / A3-6 / A13-7. `GET /metrics` is a top-level mount carrying
/// `auth_bearer`'s loopback bypass; it was missing the Host guard that
/// `GET /api/metrics` has, so a rebound page could read it (request
/// counts, embedder health, per-kb labels). Fails without the
/// `host_guard` route_layer in `prometheus_router`.
#[tokio::test]
async fn rebound_host_refused_on_prometheus_metrics_through_real_router() {
    let (_tmp, addr) = boot(false).await;
    let (status, resp) = raw(addr, "GET", "/metrics", "attacker.example:4000", None).await;
    assert_host_refused(status, &resp, "GET /metrics on a rebound Host");
    // ...and the guard sits before auth (forged XFF + token configured).
    let (_tmp2, addr2) = boot(true).await;
    let (status, resp) = raw(
        addr2,
        "GET",
        "/metrics",
        "attacker.example:4000",
        Some("8.8.8.8"),
    )
    .await;
    assert_host_refused(status, &resp, "GET /metrics, rebound Host + forged XFF");
    // a legitimate loopback scrape still works
    let (status, resp) = raw(addr, "GET", "/metrics", "localhost", None).await;
    assert_eq!(
        status, 200,
        "loopback /metrics must still be served: {resp}"
    );
}

/// A1.f5 / A13.f2 STRUCTURAL route inventory. axum's `Router` exposes no
/// route table, so the table is read from the one place it is written:
/// the final expression of `build_router` in `src/router.rs`. Every
/// `.route(`, `.nest(`, `.merge(` and `.fallback(` mounted at the top level
/// must be CLASSIFIED below as guarded or exempt - a new mount that is in
/// neither list fails here with "classify me", it cannot slip in
/// unguarded. For each guarded mount the test then (a) asserts the source
/// of that mount really carries `host_guard`, and (b) drives a rebound Host
/// at it through the real router and requires the guard's 403. For each
/// exempt mount it requires a POSITIVE answer (not merely "no refusal
/// URN"), so an exempt route that broke outright cannot pass vacuously.
fn top_level_mounts() -> Vec<(String, String)> {
    let src = include_str!("../src/router.rs");
    let start = src
        .find("    Router::new()\n        .nest(\"/api\", api)")
        .expect("build_router's final expression moved - update this walk");
    let body: String = src[start..]
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut mounts = Vec::new();
    for (needle, kind) in [
        (".route(\"", "route"),
        (".nest(\"", "nest"),
        (".merge(", "merge"),
        (".fallback(", "fallback"),
    ] {
        let mut from = 0;
        while let Some(i) = body[from..].find(needle) {
            let at = from + i + needle.len();
            let end = body[at..]
                .find(['"', '(', ')', ',', '\n'])
                .map(|e| at + e)
                .unwrap_or(body.len());
            mounts.push((kind.to_string(), body[at..end].trim().to_string()));
            from = at;
        }
    }
    mounts
}

/// The text between two markers of a source file.
fn between<'a>(src: &'a str, from: &str, to: &str) -> &'a str {
    let a = src.find(from).unwrap_or_else(|| panic!("`{from}` moved"));
    let b = src[a..].find(to).map(|b| a + b).unwrap_or(src.len());
    &src[a..b]
}

#[tokio::test]
async fn route_inventory_every_top_level_mount_is_classified_and_behaves() {
    let router_src = include_str!("../src/router.rs");
    let metrics_src = include_str!("../src/routes/metrics.rs");
    let dist = tempfile::tempdir().unwrap();
    std::fs::write(
        dist.path().join("index.html"),
        "<html><head><title>kb</title></head><body><div id=\"root\"></div></body></html>",
    )
    .unwrap();
    let (_tmp, addr) = boot_with(
        false,
        ServerSection::default(),
        Some(dist.path().to_path_buf()),
    )
    .await;

    let mounts = top_level_mounts();
    assert!(
        mounts.len() >= 6,
        "the walk found too little of build_router: {mounts:?}"
    );
    for (kind, name) in &mounts {
        match (kind.as_str(), name.as_str()) {
            // ---- guarded -------------------------------------------------
            ("nest", "/api") => {
                let api = between(
                    router_src,
                    "    let api = Router::new()",
                    "    // U2 (v0.25 quick capture) TRAP",
                );
                assert!(
                    api.trim_end().ends_with("host_guard));"),
                    "the /api nest must end with the host_guard layer (outermost)"
                );
                let (status, resp) =
                    raw(addr, "GET", "/api/kbs", "attacker.example:4000", None).await;
                assert_host_refused(status, &resp, "GET /api/kbs");
            }
            ("merge", "capture_share") => {
                let block = between(router_src, "let capture_share", "    Router::new()\n");
                assert!(block.contains("host_guard"), "capture_share lost its guard");
                let (status, resp) =
                    raw(addr, "POST", "/capture", "attacker.example:4000", None).await;
                assert_host_refused(status, &resp, "POST /capture");
            }
            ("merge", "routes::metrics::prometheus_router") => {
                let block = between(metrics_src, "pub fn prometheus_router", "\n}\n");
                assert!(block.contains("host_guard"), "/metrics lost its guard");
                let (status, resp) =
                    raw(addr, "GET", "/metrics", "attacker.example:4000", None).await;
                assert_host_refused(status, &resp, "GET /metrics");
            }
            // ---- exempt, each with a positive expectation ----------------
            ("merge", "routes::dispatch::api_trailing_slash_router") => {
                let (status, resp) = raw(addr, "GET", "/api/", "attacker.example:4000", None).await;
                assert_eq!(status, 404, "/api/ must be the problem+json 404: {resp}");
                assert!(
                    resp.contains(kb_server::routes::dispatch::NO_SUCH_ROUTE),
                    "/api/ must be the no-such-route problem, not the SPA shell: {resp}"
                );
            }
            ("route", "/healthz") => {
                let (status, resp) =
                    raw(addr, "GET", "/healthz", "attacker.example:4000", None).await;
                assert_eq!(status, 200, "liveness must answer on any Host: {resp}");
            }
            ("fallback", "routes::dispatch::fallback") => {
                // The SPA fallback is guarded INSIDE the dispatcher: a
                // refused Host gets the plain shell (200, root div), never
                // the guard's URN and never corpus metadata.
                let (status, resp) = raw(addr, "GET", "/", "attacker.example:4000", None).await;
                assert_eq!(status, 200, "the shell must be served: {resp}");
                assert!(resp.contains("id=\"root\""), "not the SPA shell: {resp}");
                assert!(!resp.contains(kb_server::middleware::ERR_HOST_REFUSED));
            }
            (k, n) => panic!(
                "top-level mount `.{k}({n})` in build_router is not classified in \
                 tests/host_guard_router.rs - decide whether it needs host_guard and \
                 add it to the match above (A1.f5)"
            ),
        }
    }
}

/// A1-5. The permalink shell reads the corpus (OpenGraph title/summary,
/// moved-path 301), so it must not be a metadata oracle for a rebound page.
/// Needs a real SPA shell (a fixture dist), because without one every
/// fallback is `spa-unavailable` and the test would pass vacuously: the
/// positive control (an ADMITTED Host sees `og:title`) proves the channel
/// exists in this harness, and the rebound Host must get none of it.
#[tokio::test]
async fn permalink_shell_is_not_a_metadata_oracle_for_a_rebound_host() {
    let dist = tempfile::tempdir().unwrap();
    std::fs::write(
        dist.path().join("index.html"),
        "<html><head><title>kb</title></head><body><div id=\"root\"></div></body></html>",
    )
    .unwrap();
    let (_tmp, addr) = boot_with(
        false,
        ServerSection::default(),
        Some(dist.path().to_path_buf()),
    )
    .await;
    let body = |r: &str| r.split("\r\n\r\n").nth(1).unwrap_or("").to_string();

    // positive control: wait for the seed doc to be indexed
    let mut admitted = String::new();
    for _ in 0..80 {
        let (_, r) = raw(addr, "GET", "/a/smoke/seed.md", "localhost", None).await;
        admitted = body(&r);
        if admitted.contains("og:title") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    assert!(
        admitted.contains("og:title"),
        "control: an admitted Host must see the OG splice, got: {admitted}"
    );

    let (s1, hit) = raw(
        addr,
        "GET",
        "/a/smoke/seed.md",
        "attacker.example:4000",
        None,
    )
    .await;
    let (s2, miss) = raw(
        addr,
        "GET",
        "/a/smoke/nope.md",
        "attacker.example:4000",
        None,
    )
    .await;
    assert_eq!(s1, s2, "status must not distinguish a real doc from a miss");
    assert_eq!(
        body(&hit),
        body(&miss),
        "shell bytes must not depend on the path"
    );
    assert!(
        !body(&hit).contains("og:title"),
        "a refused Host must not receive OpenGraph corpus metadata"
    );
}

/// A1-1 end to end through the real router and `from_server_section`: a
/// same-host TLS proxy (peer 127.0.0.1) forwarding the published name.
#[tokio::test]
async fn parent_origin_host_is_admitted_through_real_router() {
    let server = ServerSection {
        parent_origin: "https://kb.example.com".to_string(),
        ..ServerSection::default()
    };
    let (_tmp, addr) = boot_with(false, server, None).await;
    let (status, resp) = raw(addr, "GET", "/api/identity", "kb.example.com", None).await;
    assert_eq!(
        status, 200,
        "the parent_origin host must be admitted: {resp}"
    );
    let (status, resp) = raw(addr, "GET", "/api/identity", "attacker.example", None).await;
    assert_host_refused(
        status,
        &resp,
        "an unlisted name beside a configured parent_origin",
    );
}

/// GCONF - the guest Host through the REAL router, on the three routes the
/// Host guard protects: `/api`, `POST /capture` and `/metrics` answer the
/// uniform empty 404 there (not the host-refused 403 a rebound name gets),
/// with or without a forged `X-Forwarded-For`, while the same routes keep
/// refusing a rebound name exactly as before.
#[tokio::test]
async fn guest_host_is_the_uniform_404_on_api_capture_and_metrics_through_real_router() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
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
        guest: kb_core::config::GuestSection {
            enabled: true,
            hostname: "guest.example.com".to_string(),
            corpora: vec!["smoke".to_string()],
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths_and_spa(cfg, paths, None)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;

    for (method, path) in [
        ("GET", "/api/identity"),
        ("GET", "/api/kbs"),
        ("POST", "/capture"),
        ("GET", "/metrics"),
    ] {
        for xff in [None, Some("8.8.8.8")] {
            let (status, resp) = raw(addr, method, path, "guest.example.com", xff).await;
            assert_eq!(status, 404, "{method} {path} on the guest Host: {resp}");
            assert!(
                !resp.contains(kb_server::middleware::ERR_HOST_REFUSED),
                "the guest Host gets the uniform 404, not the host-refused 403: {resp}"
            );
            let lower = resp.to_ascii_lowercase();
            assert!(lower.contains("cache-control: no-store"), "{resp}");
            assert!(!lower.contains("content-type"), "{resp}");
            // The body is empty: nothing after the blank line.
            assert_eq!(resp.split("\r\n\r\n").nth(1), Some(""), "{resp}");
        }
        // The same route still refuses a rebound name.
        let (status, resp) = raw(addr, method, path, "attacker.example:4000", None).await;
        assert_host_refused(status, &resp, &format!("{method} {path} on a rebound Host"));
    }
}
