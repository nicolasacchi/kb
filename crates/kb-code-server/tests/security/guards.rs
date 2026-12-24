//! SEC-02 — end-to-end coverage for the Origin/Host allowlist and the
//! `X-Kbc-Request: 1` mutation header, layered on the whole `/api` nest
//! (`router::build_router`).
//!
//! The contract these tests pin, in the order the middleware evaluates it:
//!
//! 1. **Admission for allowed callers is BYTE-IDENTICAL to pre-V70-A2.**
//!    A plain loopback request with no `Origin` gets the same status and
//!    the same body it always did — reads, mutations, loopback-only
//!    routes, and 404s alike. That is the first four tests, and it is the
//!    property the whole unit is judged on: a guard that changes the happy
//!    path is a regression wearing a security hat.
//! 2. A rebound `Host` is refused with the typed 403 — on EVERY tier,
//!    including the loopback-only sub-router (which otherwise 404s a
//!    non-loopback caller) and `/api/audit`.
//! 3. A foreign `Origin` is refused; a loopback origin, the request's own
//!    `Host`, and a configured `[server] hostnames` entry are not.
//! 4. A browser-originated mutation without `X-Kbc-Request` is refused —
//!    which is the guard that stops `http://localhost:3000` (an allowed
//!    ORIGIN, since it is loopback) from driving a mutation.
//! 5. `[security] strict_request_header = true` extends (4) to
//!    Origin-less callers.

use kb_code_server::config::{
    KbCodeConfig, KbDaemonSection, RepoEntry, SecuritySection, ServerSection,
};
use kb_core::paths::KbPaths;
use std::path::Path;

use crate::common::git;

fn fixture_repo() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "user.name", "Test"]);
    std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "c1"]);
    tmp
}

async fn boot(
    path: &Path,
    server: ServerSection,
    security: SecuritySection,
) -> (tempfile::TempDir, String) {
    let cfg = KbCodeConfig {
        server,
        security,
        repos: vec![RepoEntry {
            name: "fx".to_string(),
            path: std::fs::canonicalize(path).unwrap(),
            projects: Vec::new(),
        }],
        kb_daemon: KbDaemonSection {
            enabled: false,
            url: Some("http://127.0.0.1:0".to_string()),
            token_file: None,
            public_url: None,
        },
        ..KbCodeConfig::default()
    };
    let tmp = tempfile::tempdir().unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "kb-code");
    let (addr, _task) = kb_code_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    (tmp, format!("http://{addr}"))
}

async fn boot_default(path: &Path) -> (tempfile::TempDir, String) {
    boot(path, ServerSection::default(), SecuritySection::default()).await
}

/// The typed refusal shape every guard returns.
async fn assert_problem(resp: reqwest::Response, urn: &str) {
    assert_eq!(resp.status(), 403, "expected a typed 403");
    assert_eq!(
        resp.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/problem+json"),
    );
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["type"].as_str(), Some(urn), "body: {body}");
    assert_eq!(body["status"].as_i64(), Some(403));
}

// --- 1. the happy path is unchanged --------------------------------------

#[tokio::test]
async fn a_plain_loopback_read_is_admitted_unchanged() {
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{base}/api/repos"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["repos"][0]["name"].as_str(), Some("fx"));

    // ...and so is the unauthenticated liveness probe OUTSIDE the nest.
    let resp = client.get(format!("{base}/healthz")).send().await.unwrap();
    assert_eq!(resp.status(), 200);
}

#[tokio::test]
async fn a_plain_loopback_mutation_needs_no_header_when_no_origin_is_sent() {
    // The CLI/curl/in-process-test posture: no `Origin`, no header, and
    // the mutation is admitted exactly as it was pre-V70-A2. `POST
    // /api/backfill` is an ordinary bearer-tier mutation with no body.
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/backfill?repo=fx"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        200,
        "a header-less local POST must still pass"
    );
}

#[tokio::test]
async fn a_404_on_an_unknown_api_path_is_still_a_404() {
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let resp = reqwest::Client::new()
        .get(format!("{base}/api/nope"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
}

#[tokio::test]
async fn the_spa_fallback_carries_the_csp() {
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    // This daemon booted with no SPA dist, so the fallback is the
    // `spa-unavailable` 404 — which still carries the header set (the
    // point of applying them at ONE place).
    let resp = reqwest::Client::new()
        .get(format!("{base}/"))
        .send()
        .await
        .unwrap();
    let csp = resp
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert_eq!(csp, kb_code_server::spa::CSP);
    assert_eq!(
        resp.headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        resp.headers()
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
}

// --- 2. Host --------------------------------------------------------------

#[tokio::test]
async fn a_rebound_host_is_refused_on_every_tier() {
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let client = reqwest::Client::new();

    for (method, path) in [
        // bearer read
        ("GET", "/api/repos"),
        // the audit read
        ("GET", "/api/audit"),
        // OL PRES2 - the kb presence relay
        ("GET", "/api/kb/presence"),
        // loopback-only tier — normally a 404 for a stranger, a 403 here:
        // the guard runs OUTSIDE `loopback_only`. That is not a route
        // oracle: an UNMATCHED `/api/...` path never reaches the nested
        // router's layers at all (axum falls through to the OUTER
        // fallback), so it 404s with or without a hostile Host — see
        // `a_404_on_an_unknown_api_path_is_still_a_404`.
        ("POST", "/api/checkout"),
    ] {
        let req = match method {
            "GET" => client.get(format!("{base}{path}")),
            _ => client.post(format!("{base}{path}")),
        };
        let resp = req.header("Host", "attacker.example").send().await.unwrap();
        assert_problem(resp, "urn:kb:errors:origin-refused").await;
    }
}

/// A13.f2, kb-code half. Every top-level mount of `build_router` must be the
/// host-guarded `/api` nest or on the explicit exempt list below; a new
/// top-level `.nest/.route/.merge/.fallback` fails here until it is guarded
/// or consciously exempted. The mounts are read from the source of the final
/// `Router::new()` expression, so the inventory cannot drift from the router.
#[tokio::test]
async fn top_level_mounts_are_host_guarded_or_exempt() {
    const SRC: &str = include_str!("../../src/router.rs");
    // Exempt: unauthenticated liveness probe and the SPA fallback (static
    // assets, no data). Everything else must live under the guarded nest.
    const EXEMPT_ROUTES: &[&str] = &["/healthz"];

    let code: String = SRC
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let start = code
        .rfind("Router::new()")
        .expect("final Router::new() expression");
    let tail = &code[start..];
    let end = tail
        .find(".with_state(")
        .expect("with_state ends the router");
    let expr = &tail[..end];

    let mut mounts: Vec<(String, String)> = Vec::new();
    for kind in [".nest(", ".route(", ".merge(", ".fallback("] {
        let mut rest = expr;
        while let Some(i) = rest.find(kind) {
            let after = &rest[i + kind.len()..];
            let arg = if kind == ".nest(" || kind == ".route(" {
                let q1 = after.find('"').expect("path literal");
                let q2 = after[q1 + 1..].find('"').expect("path literal end");
                after[q1 + 1..q1 + 1 + q2].to_string()
            } else {
                String::new()
            };
            mounts.push((kind.trim_matches(|c| c == '.' || c == '(').to_string(), arg));
            rest = after;
        }
    }
    assert!(!mounts.is_empty(), "no mounts parsed - extractor is broken");

    let mut saw_api_nest = false;
    let mut saw_fallback = false;
    for (kind, path) in &mounts {
        match (kind.as_str(), path.as_str()) {
            ("nest", "/api") => saw_api_nest = true,
            ("route", p) if EXEMPT_ROUTES.contains(&p) => {}
            ("fallback", _) => saw_fallback = true,
            other => panic!(
                "top-level mount {other:?} in build_router is neither the guarded /api nest nor \
                 exempt; layer origin_host_guard on it or add it to EXEMPT_ROUTES with a test"
            ),
        }
    }
    assert!(saw_api_nest && saw_fallback, "mounts: {mounts:?}");
    // The nest is only guarded if the router it mounts carries the layer.
    assert!(
        code.contains("let api_all") && {
            let a = code.find("let api_all").unwrap();
            code[a..start].contains("security::origin::origin_host_guard")
        },
        "api_all must be layered with origin_host_guard"
    );

    // Positive behaviour under a rebound Host.
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{base}/api/repos"))
        .header("Host", "attacker.example")
        .send()
        .await
        .unwrap();
    assert_problem(resp, "urn:kb:errors:origin-refused").await;
    let resp = client
        .get(format!("{base}/healthz"))
        .header("Host", "attacker.example")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "/healthz is exempt");
    let resp = client
        .get(format!("{base}/some/spa/path"))
        .header("Host", "attacker.example")
        .send()
        .await
        .unwrap();
    assert!(
        resp.status() == 200 || resp.status() == 404,
        "SPA fallback is exempt (static shell), got {}",
        resp.status()
    );
}

/// F1, kb-code half. A rebound page sets `X-Forwarded-For` itself (it is not
/// a forbidden request header). The gate used to resolve "is the peer
/// loopback" THROUGH that header, so one forged value switched the Host
/// check off - and with `KB_ALLOW_NO_AUTH` that was the whole API. The gate
/// is now the raw TCP peer: a forged XFF must still get the typed 403, not
/// a 401/200 from the layers behind it.
#[tokio::test]
async fn a_forged_x_forwarded_for_cannot_switch_the_host_check_off() {
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let client = reqwest::Client::new();
    for xff in ["203.0.113.9", "8.8.8.8, 1.1.1.1", "127.0.0.1, 203.0.113.9"] {
        let resp = client
            .get(format!("{base}/api/repos"))
            .header("Host", "attacker.example")
            .header("X-Forwarded-For", xff)
            .send()
            .await
            .unwrap();
        assert_problem(resp, "urn:kb:errors:origin-refused").await;
    }
    // ...while the honest name with the same header is NOT refused by the
    // Host guard (auth, which does consult XFF, may still 401 it - that is a
    // different layer and the correct answer for a non-loopback client).
    let resp = client
        .get(format!("{base}/api/repos"))
        .header("X-Forwarded-For", "203.0.113.9")
        .send()
        .await
        .unwrap();
    assert_ne!(resp.status(), 403, "honest Host must pass the Host guard");
}

/// O10, kb-code half. A `Host` header that is present but not valid UTF-8
/// is an unreadable NAME, not an absent one: it must be refused, never
/// waved through as "no name".
#[tokio::test]
async fn an_unreadable_host_header_is_refused_not_treated_as_absent() {
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let resp = reqwest::Client::new()
        .get(format!("{base}/api/repos"))
        .header(
            "Host",
            reqwest::header::HeaderValue::from_bytes(b"attacker\xff.example").unwrap(),
        )
        .send()
        .await
        .unwrap();
    assert_problem(resp, "urn:kb:errors:origin-refused").await;
}

#[tokio::test]
async fn a_configured_hostname_is_admitted() {
    let repo = fixture_repo();
    let (_tmp, base) = boot(
        repo.path(),
        ServerSection {
            hostnames: vec!["kbc.example".to_string()],
            ..Default::default()
        },
        SecuritySection::default(),
    )
    .await;
    let resp = reqwest::Client::new()
        .get(format!("{base}/api/repos"))
        .header("Host", "kbc.example")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
}

// --- 3. Origin ------------------------------------------------------------

#[tokio::test]
async fn a_foreign_origin_is_refused_and_a_loopback_one_is_not() {
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{base}/api/repos"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_problem(resp, "urn:kb:errors:origin-refused").await;

    // OL PRES2 - the presence relay is behind the same Origin guard.
    let resp = client
        .get(format!("{base}/api/kb/presence"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_problem(resp, "urn:kb:errors:origin-refused").await;

    // A loopback origin passes the ALLOWLIST — deliberately, so read
    // admission is byte-identical to today. What stops it mutating is the
    // header guard below, not this one.
    let resp = client
        .get(format!("{base}/api/repos"))
        .header("Origin", "http://localhost:3000")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
}

/// A page of another site cannot read a reply, but an image on it still made
/// the daemon do the work.
#[tokio::test]
async fn another_site_can_link_to_a_read_but_not_embed_it() {
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let client = reqwest::Client::new();
    let get = |mode: &'static str, dest: &'static str| {
        client
            .get(format!("{base}/api/repos"))
            .header("Sec-Fetch-Site", "cross-site")
            .header("Sec-Fetch-Mode", mode)
            .header("Sec-Fetch-Dest", dest)
    };

    let image = get("no-cors", "image").send().await.unwrap();
    assert_problem(image, "urn:kb:errors:origin-refused").await;

    let link = get("navigate", "document").send().await.unwrap();
    assert_eq!(link.status(), 200);

    // An allowed cross-origin caller is judged by its Origin alone.
    let allowed = get("cors", "empty")
        .header("Origin", "http://localhost:3000")
        .send()
        .await
        .unwrap();
    assert_eq!(allowed.status(), 200);
}

// --- 4. the mutation header ----------------------------------------------

#[tokio::test]
async fn a_browser_mutation_without_the_header_is_refused() {
    // The residual SEC-02 case: another localhost page. Its Origin is
    // allowed (loopback), its peer is loopback (so every gate in the
    // router admits it) — and it still cannot mutate.
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/backfill?repo=fx"))
        .header("Origin", "http://localhost:3000")
        .send()
        .await
        .unwrap();
    assert_problem(resp, "urn:kb:errors:missing-request-header").await;
}

#[tokio::test]
async fn a_browser_mutation_with_the_header_is_admitted() {
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/backfill?repo=fx"))
        .header("Origin", "http://localhost:3000")
        .header("X-Kbc-Request", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
}

#[tokio::test]
async fn a_browser_read_never_needs_the_header() {
    let repo = fixture_repo();
    let (_tmp, base) = boot_default(repo.path()).await;
    let resp = reqwest::Client::new()
        .get(format!("{base}/api/repos"))
        .header("Origin", "http://localhost:4747")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
}

#[tokio::test]
async fn strict_mode_extends_the_header_requirement_to_origin_less_callers() {
    let repo = fixture_repo();
    let (_tmp, base) = boot(
        repo.path(),
        ServerSection::default(),
        SecuritySection {
            strict_request_header: true,
            ..Default::default()
        },
    )
    .await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/backfill?repo=fx"))
        .send()
        .await
        .unwrap();
    assert_problem(resp, "urn:kb:errors:missing-request-header").await;

    let resp = client
        .post(format!("{base}/api/backfill?repo=fx"))
        .header("X-Kbc-Request", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
}

#[tokio::test]
async fn the_mutation_header_exemption_set_is_pinned() {
    // ONE exemption, and it is a reviewed decision (see
    // `security::origin::MUTATION_HEADER_EXEMPT_PREFIXES`' doc): kb's own
    // reader SPA drives `PUT /api/doc-lens/pin` cross-origin and does not
    // send this header. Pinned so a later route cannot join the set by
    // accident — the same contract `cors_layer_route_set_is_pinned` holds
    // for the ACAO-carrying set.
    assert_eq!(
        kb_code_server::security::origin::MUTATION_HEADER_EXEMPT_PREFIXES,
        &["/api/doc-lens/pin"]
    );
}
