//! GCONF - the guest Host through the REAL router.
//!
//! `[guest]` is a third trust boundary. Until a surface unit mounts `/g/v1`,
//! the guest Host answers ONE uniform empty 404 on every path, whatever the
//! request carries, mounted or not. The diversion is one outermost layer
//! (`middleware::guest_boundary`) so no route, fallback, static mount or
//! FUTURE top-level route can be reached on that Host: this file discovers
//! the top-level mounts from `router.rs` (the same walk as
//! `host_guard_router.rs`), so a mount added later is covered without editing
//! the test.
//!
//! Raw HTTP/1.1 over a socket, because the `Host` header is the value under
//! test and `reqwest` derives it from the URL.

mod common;

use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use std::net::SocketAddr;
use std::path::Path;

const GUEST_HOST: &str = "guest.example.com";
const READER_HOST: &str = "reader.example.com";
const TOKEN: &str = "test-token-fixture-deadbeef";

/// What a request answered, normalised so two answers compare byte for byte:
/// status line, headers (lower-cased, `date` dropped, sorted), body.
#[derive(Debug, PartialEq, Eq, Clone)]
struct Answer {
    status: u16,
    headers: Vec<String>,
    body: String,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        let prefix = format!("{name}: ");
        self.headers
            .iter()
            .find_map(|h| h.strip_prefix(prefix.as_str()))
    }
}

async fn raw(
    addr: SocketAddr,
    method: &str,
    path: &str,
    host: &str,
    extra: &[(&str, &str)],
) -> Answer {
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
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut headers: Vec<String> = lines
        .map(|l| l.to_ascii_lowercase())
        .filter(|l| !l.starts_with("date:"))
        .collect();
    headers.sort();
    Answer {
        status,
        headers,
        body: body.to_string(),
    }
}

/// A daemon with two plain kbs (`alpha` is the `/capture` destination, so
/// `beta` is the one a surface may expose), a fixture SPA shell and an
/// operator token, serving the real router on a random port.
async fn boot(extra_config: &str) -> (tempfile::TempDir, SocketAddr) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for kb in ["alpha", "beta"] {
        let dir = root.join(format!("{kb}-src"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("seed.md"), "# seed\n\none doc\n").unwrap();
    }
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(
        dist.join("index.html"),
        "<html><head><title>kb</title></head><body><div id=\"root\"></div></body></html>",
    )
    .unwrap();
    let daemon_name = format!("test-{}", root.file_name().unwrap().to_string_lossy());
    let toml = format!(
        "[daemon]\nname = \"{daemon_name}\"\n\
         [defaults]\ndisable_embedder_fallback = true\n\
         [kb.alpha]\npath = \"{a}\"\n\
         [kb.beta]\npath = \"{b}\"\n\
         {extra_config}\n",
        a = root.join("alpha-src").display(),
        b = root.join("beta-src").display(),
    );
    let cfg = KbConfig::from_toml_str(&toml).expect("config parses");
    let paths = KbPaths::rooted_at(root, daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths_and_spa(cfg, paths, Some(dist))
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr)
}

fn guest_on() -> String {
    format!("[guest]\nenabled = true\nhostname = \"{GUEST_HOST}\"\ncorpora = [\"beta\"]\n")
}

/// The top-level mounts of `build_router`, read from the one place they are
/// written (the walk of `host_guard_router.rs::top_level_mounts`).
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

/// Every (method, path) the guest Host must answer identically: each
/// discovered `.route`/`.nest` path (a nest also at a child path), plus the
/// fixed list of paths that matter whatever the router looks like today.
fn probes() -> Vec<(&'static str, String)> {
    let mounts = top_level_mounts();
    assert!(
        mounts.iter().any(|(k, n)| k == "nest" && n == "/api")
            && mounts.iter().any(|(k, n)| k == "route" && n == "/healthz"),
        "the walk found too little of build_router: {mounts:?}"
    );
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for (kind, name) in &mounts {
        if (kind == "route" || kind == "nest") && name.starts_with('/') {
            out.push(("GET", name.clone()));
            out.push(("POST", name.clone()));
            if kind == "nest" {
                out.push(("GET", format!("{}/zzz", name.trim_end_matches('/'))));
            }
        }
    }
    out.extend(fixed_probes());
    out
}

/// The probes that matter whatever the router looks like today.
fn fixed_probes() -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for (m, p) in [
        ("GET", "/"),
        ("GET", "/a/x"),
        ("GET", "/assets/x.js"),
        ("GET", "/api/kbs"),
        ("POST", "/api/kbs"),
        ("GET", "/api/"),
        ("GET", "/api/zzz"),
        ("POST", "/capture"),
        ("GET", "/metrics"),
        ("GET", "/healthz"),
        ("POST", "/healthz"),
        ("GET", "/g/v1/"),
        ("GET", "/g/v1"),
        ("GET", "/r/x/"),
        ("DELETE", "/api/kb/beta"),
        ("POST", "/api/sessions/find"),
        ("POST", "/api/sessions/other-end"),
        ("POST", "/api/slates-search"),
        ("POST", "/api/search/words"),
        ("POST", "/api/lookup"),
    ] {
        out.push((m, p.to_string()));
    }
    out
}

/// Header sets a hostile or merely confused caller could send. None may
/// change the answer.
fn variants() -> Vec<Vec<(&'static str, &'static str)>> {
    let bearer = format!("Bearer {TOKEN}");
    // The strings must outlive the vec: leak the one bearer (test process).
    let bearer: &'static str = Box::leak(bearer.into_boxed_str());
    vec![
        vec![],
        vec![("Authorization", bearer)],
        vec![("X-Kb-Token", TOKEN)],
        vec![("Remote-User", "operator")],
        vec![(
            "Authorization",
            "Bearer kbg_notarealtokennotarealtokennotarealtoken1",
        )],
        vec![("Origin", "null")],
        vec![("Origin", "https://evil.example")],
        vec![("Origin", "http://guest.example.com")],
        vec![("X-Forwarded-For", "8.8.8.8")],
        vec![("Authorization", bearer), ("Origin", "null")],
    ]
}

/// `surface_mounted`: a MOUNTED guest surface answers under `/g/v1` with its
/// own pre-auth 401 (GHOST1, pinned in `guest_surface.rs`), so those paths
/// leave this probe set; every other path, and every path of an UNMOUNTED
/// guest, stays one uniform 404.
async fn assert_one_uniform_404(addr: SocketAddr, what: &str, surface_mounted: bool) {
    let mut reference: Option<(String, Answer)> = None;
    let mut n = 0;
    let keep = |p: &(&'static str, String)| !(surface_mounted && p.1.starts_with("/g/v1"));
    let all_probes: Vec<_> = probes().into_iter().filter(keep).collect();
    let all_variants = variants();
    // Every fixed probe is present, and the discovery found at least one
    // mount beyond them (a mount added to the router is then covered).
    let fixed: Vec<_> = fixed_probes().into_iter().filter(keep).collect();
    assert!(
        fixed.iter().all(|f| all_probes.contains(f)),
        "a fixed probe went missing"
    );
    assert!(
        all_probes.len() > fixed.len(),
        "the discovered-mount subset is empty: {all_probes:?}"
    );
    for (method, path) in &all_probes {
        for extra in &all_variants {
            let got = raw(addr, method, path, GUEST_HOST, extra).await;
            let label = format!("{what}: {method} {path} {extra:?}");
            match &reference {
                None => {
                    assert_eq!(got.status, 404, "{label}: {got:?}");
                    assert!(got.body.is_empty(), "{label}: body must be empty: {got:?}");
                    assert_eq!(
                        got.header("cache-control"),
                        Some("no-store"),
                        "{label}: {got:?}"
                    );
                    assert!(
                        got.header("content-type").is_none(),
                        "{label}: no Content-Type: {got:?}"
                    );
                    assert!(
                        !got.headers.iter().any(|h| h.starts_with("set-cookie")),
                        "{label}: {got:?}"
                    );
                    reference = Some((label, got));
                }
                Some((first, want)) => {
                    assert_eq!(&got, want, "{label} must be byte-identical to {first}");
                }
            }
            n += 1;
        }
    }
    assert_eq!(
        n,
        all_probes.len() * all_variants.len(),
        "{what}: a probe/variant pair was skipped"
    );
}

/// THE property: with `[guest]` enabled, every request on the guest Host is
/// answered by the same bytes, whatever the path, method or headers. Fails if
/// the layer's Guest test never matches (canary 11): the SPA shell, `/healthz`
/// and the `/api` problem bodies would answer.
// invariant:4 the guest surface is a third token-gated boundary: no operator authority
#[tokio::test]
async fn the_guest_host_answers_one_uniform_404_everywhere() {
    let (_tmp, addr) = boot(&guest_on()).await;
    assert_one_uniform_404(addr, "mounted", true).await;
}

/// Mounted or not: a guest section the daemon refuses to mount (here, an
/// empty ceiling) still diverts its Host to the same 404.
// invariant:4 the guest surface is a third token-gated boundary: no operator authority
#[tokio::test]
async fn the_guest_host_is_the_uniform_404_even_when_unmounted() {
    let cfg = format!("[guest]\nenabled = true\nhostname = \"{GUEST_HOST}\"\n");
    let (_tmp, addr) = boot(&cfg).await;
    assert_one_uniform_404(addr, "unmounted", false).await;
}

/// The operator Host is untouched by a mounted guest: the shell, liveness and
/// `/api` answer as ever, and identity reports the guest flags.
// invariant:4 the guest surface is a third token-gated boundary: no operator authority
#[tokio::test]
async fn the_operator_host_is_unaffected_by_a_mounted_guest() {
    let (_tmp, addr) = boot(&guest_on()).await;
    let host = format!("localhost:{}", addr.port());
    let h = raw(addr, "GET", "/healthz", &host, &[]).await;
    assert_eq!(h.status, 200, "{h:?}");
    assert!(h.body.contains("\"status\":\"ok\""), "{h:?}");
    let spa = raw(addr, "GET", "/", &host, &[]).await;
    assert_eq!(spa.status, 200, "{spa:?}");
    assert!(spa.body.contains("id=\"root\""), "{spa:?}");
    let id = raw(addr, "GET", "/api/identity", &host, &[]).await;
    assert_eq!(id.status, 200, "{id:?}");
    assert!(
        id.body
            .contains("\"guest\":{\"enabled\":true,\"admitted\":true}"),
        "{id:?}"
    );
    // A name that merely contains the guest name is still the operator's
    // (and so the usual rebound-host refusal).
    let near = raw(addr, "GET", "/api/kbs", "guest.example.com.evil.test", &[]).await;
    assert_eq!(near.status, 403, "{near:?}");
}

/// With `[guest]` absent the guest name is an ordinary unknown Host: exactly
/// what it answered before this unit (liveness 200, the shell 200, `/api`
/// the host-refused 403).
#[tokio::test]
async fn with_guest_off_the_guest_name_is_an_ordinary_unknown_host() {
    for cfg in [
        String::new(),
        format!("[guest]\nenabled = false\nhostname = \"{GUEST_HOST}\"\ncorpora = [\"beta\"]\n"),
    ] {
        let (_tmp, addr) = boot(&cfg).await;
        let h = raw(addr, "GET", "/healthz", GUEST_HOST, &[]).await;
        assert_eq!(h.status, 200, "{h:?}");
        assert!(h.body.contains("\"status\":\"ok\""), "{h:?}");
        let spa = raw(addr, "GET", "/", GUEST_HOST, &[]).await;
        assert_eq!(spa.status, 200, "{spa:?}");
        assert!(spa.body.contains("id=\"root\""), "{spa:?}");
        let api = raw(addr, "GET", "/api/kbs", GUEST_HOST, &[]).await;
        assert_eq!(api.status, 403, "{api:?}");
        assert!(
            api.body.contains(kb_server::middleware::ERR_HOST_REFUSED),
            "{api:?}"
        );
        let id = raw(addr, "GET", "/api/identity", "localhost", &[]).await;
        assert!(
            id.body
                .contains("\"guest\":{\"enabled\":false,\"admitted\":false}"),
            "{id:?}"
        );
    }
}

/// A guest hostname the operator (or the reader) already owns diverts
/// nothing: on that Host the surface answers exactly what it answers with
/// `[guest]` absent. Fails if `[guest]` records the colliding Host.
// invariant:4 the guest surface is a third token-gated boundary: no operator authority
#[tokio::test]
async fn a_guest_hostname_the_operator_owns_is_never_diverted() {
    let guest = |host: &str| {
        format!("[guest]\nenabled = true\nhostname = \"{host}\"\ncorpora = [\"beta\"]\n")
    };
    let reader =
        format!("[reader]\nenabled = true\nhostname = \"{READER_HOST}\"\ncorpora = [\"beta\"]\n");
    for (what, host, base) in [
        ("loopback", "localhost", String::new()),
        (
            "parent_origin",
            "kb.example.org",
            "[server]\nparent_origin = \"https://kb.example.org\"\n".to_string(),
        ),
        (
            "hostnames",
            "ops.example.org",
            "[server]\nhostnames = [\"ops.example.org\"]\n".to_string(),
        ),
        ("reader", READER_HOST, reader),
    ] {
        let (_t1, without) = boot(&base).await;
        let (_t2, with) = boot(&format!("{base}{}", guest(host))).await;
        for path in ["/", "/api/kbs", "/healthz"] {
            let a = raw(without, "GET", path, host, &[]).await;
            let b = raw(with, "GET", path, host, &[]).await;
            // `/healthz` carries uptime and `/api/kbs` the per-boot temp
            // paths: those two compare by status, the shell byte for byte.
            if path == "/" {
                assert_eq!(a, b, "{what} {path}");
            } else {
                assert_eq!(a.status, b.status, "{what} {path}: {a:?} vs {b:?}");
            }
        }
        let spa = raw(with, "GET", "/", host, &[]).await;
        assert!(
            !(spa.status == 404
                && spa.body.is_empty()
                && spa.header("content-security-policy").is_none()),
            "{what}: the Host was diverted to the empty 404: {spa:?}"
        );
    }
}

/// The reader beside the guest keeps its own answers: its uniform 404 carries
/// the reader's header set, `/api` on it is still the host-refused 403, and
/// neither differs from the guest's single answer by accident.
#[tokio::test]
async fn the_reader_host_is_unchanged_next_to_a_guest() {
    let cfg = format!(
        "{}[reader]\nenabled = true\nhostname = \"{READER_HOST}\"\ncorpora = [\"beta\"]\n",
        guest_on()
    );
    let (_tmp, addr) = boot(&cfg).await;
    let api = raw(addr, "GET", "/api/kbs", READER_HOST, &[]).await;
    assert_eq!(api.status, 403, "{api:?}");
    assert!(
        api.body.contains(kb_server::middleware::ERR_HOST_REFUSED),
        "{api:?}"
    );
    let hz = raw(addr, "GET", "/healthz", READER_HOST, &[]).await;
    assert_eq!(hz.status, 404, "{hz:?}");
    assert!(
        hz.header("content-security-policy").is_some(),
        "the reader's own refusal: {hz:?}"
    );
    let guest = raw(addr, "GET", "/healthz", GUEST_HOST, &[]).await;
    assert_eq!(guest.status, 404, "{guest:?}");
    assert!(
        guest.header("content-security-policy").is_none(),
        "{guest:?}"
    );
    assert_ne!(hz, guest);
}

fn rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The reader and guest Host names are compared with a request Host in ONE
/// place, `OriginConfig::boundary_of`. Outside `state.rs`'s
/// `impl OriginConfig`, no source file reads either stored label.
#[test]
fn the_host_boundary_is_decided_in_one_place() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    assert!(files.len() > 40, "walked too little: {}", files.len());
    let needles = [".reader_host", ".guest_host"];
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        let rel = f.strip_prefix(&src).unwrap().display().to_string();
        if rel != "state.rs" {
            for n in needles {
                assert!(
                    !text.contains(n),
                    "{rel} reads `{n}`: decide the Host with OriginConfig::boundary_of"
                );
            }
            continue;
        }
        // state.rs: every read sits inside `impl OriginConfig { .. }`.
        let start = text.find("\nimpl OriginConfig {").expect("impl moved");
        let end = start + text[start..].find("\n}\n").expect("impl end");
        for n in needles {
            let mut from = 0;
            while let Some(i) = text[from..].find(n) {
                let at = from + i;
                assert!(
                    (start..end).contains(&at),
                    "state.rs reads `{n}` outside `impl OriginConfig`"
                );
                from = at + n.len();
            }
        }
    }
    // The scan itself must see the labels where they live.
    let state = std::fs::read_to_string(src.join("state.rs")).unwrap();
    assert!(state.contains(".guest_host") && state.contains(".reader_host"));
}
