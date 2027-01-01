//! The SPA-only terminal gate over the REAL router, with a FAKE unix
//! runner: ten routes, one scripted daemon.
//!
//! The runner is a `tokio::net::UnixListener` task in the test's
//! tempdir; `runner_socket` points at it. It counts connections and
//! returns scripted replies, so "the gate never touched the runner" is
//! an observable assertion, not an assumption.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const FIXTURE_TOKEN: &str = "test-token-fixture-deadbeef";
const TERM_ID: &str = "abcd1234";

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

/// Scripted replies keyed by op, plus a connection counter to prove
/// "the gate never touched the runner", plus the raw request lines so
/// relay payloads can be asserted per test.
struct FakeRunner {
    /// Without the pings: the daemon asks one by itself once it saw a list.
    conns: Arc<AtomicUsize>,
    reqs: Arc<Mutex<Vec<serde_json::Value>>>,
    socket: std::path::PathBuf,
}

/// The reply to a one-shot op: its script, or for an unscripted `exists`
/// what the scripted `list` says about that id (a real runner answers both
/// from the same holder sockets).
fn scripted_reply(
    replies: &std::collections::HashMap<String, String>,
    req: &serde_json::Value,
    unscripted: &str,
) -> String {
    let op = req["op"].as_str().unwrap_or_default();
    if let Some(reply) = replies.get(op) {
        return reply.clone();
    }
    if op == "exists" {
        let list = replies
            .get("list")
            .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .unwrap_or_default();
        let exists = list["data"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["id"] == req["id"]));
        return format!("{{\"status\":\"ok\",\"data\":{{\"exists\":{exists}}}}}");
    }
    unscripted.to_string()
}

fn spawn_fake(
    dir: &std::path::Path,
    replies: std::collections::HashMap<String, String>,
) -> FakeRunner {
    let sock = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let reqs: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let counter = conns.clone();
    let sink = reqs.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => return,
            };
            let counter = counter.clone();
            let replies = replies.clone();
            let sink = sink.clone();
            tokio::spawn(async move {
                let mut line = String::new();
                let mut reader = tokio::io::BufReader::new(stream);
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let parsed: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                if parsed["op"] != "ping" {
                    counter.fetch_add(1, Ordering::SeqCst);
                }
                let reply = scripted_reply(
                    &replies,
                    &parsed,
                    "{\"status\":\"err\",\"code\":\"not-found\",\"message\":\"no script\"}",
                );
                sink.lock().unwrap().push(parsed);
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    FakeRunner {
        conns,
        reqs,
        socket: sock,
    }
}

fn list_reply(ids: &[&str]) -> String {
    let items: Vec<serde_json::Value> = ids
        .iter()
        .map(|id| {
            serde_json::json!({
                "id": id,
                "harness": "omp",
                "cwd": "/work/proj",
                "started_unix": 1234567890,
                "resume_sid": null,
                "pane_pid": 4242,
                "cols": 120,
                "rows": 40,
                "bracket_paste_flag": true,
                "pane_dead": false,
                "exit_code": null,
                "grid_owner": null,
            })
        })
        .collect();
    serde_json::json!({"status":"ok","data":items}).to_string()
}

fn ok_reply(data: &str) -> String {
    format!("{{\"status\":\"ok\",\"data\":{data}}}")
}

async fn boot(
    terminal: TerminalSection,
    fake: &FakeRunner,
    with_token: bool,
) -> (tempfile::TempDir, std::net::SocketAddr) {
    boot_with(terminal, fake, with_token).await
}

async fn boot_with(
    terminal: TerminalSection,
    fake: &FakeRunner,
    with_token: bool,
) -> (tempfile::TempDir, std::net::SocketAddr) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();

    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
    let mut terminal = terminal;
    terminal.runner_socket = Some(fake.socket.clone());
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
    if with_token {
        std::fs::create_dir_all(&paths.config).unwrap();
        std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    }
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr)
}

fn enabled_terminal() -> TerminalSection {
    TerminalSection {
        enabled: Some(true),
        ..Default::default()
    }
}

fn base_url(addr: std::net::SocketAddr) -> String {
    format!("http://{addr}")
}

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

fn origin_header(addr: std::net::SocketAddr) -> String {
    format!("http://{addr}")
}

async fn body_text(resp: reqwest::Response) -> (u16, String) {
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    (status, text)
}

fn assert_problem(text: &str, urn_tail: &str) {
    assert!(
        text.contains(urn_tail),
        "response must carry {urn_tail}, got: {text}"
    );
}

#[tokio::test]
async fn disabled_by_default_returns_bodiless_404_on_every_terms_route() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(TerminalSection::default(), &fake, false).await;
    let c = client();
    let origin = origin_header(addr);
    // Every route with valid Origin+intent → 404 empty body, no
    // content-type, fake runner saw 0 connections.
    let routes: Vec<(&str, &str, Option<&str>)> = vec![
        ("GET", "/api/terms", None),
        ("POST", "/api/terms", Some("{}")),
        ("POST", "/api/terms/abcd1234/ticket", Some("{}")),
        (
            "POST",
            "/api/terms/abcd1234/paste",
            Some("{\"text\":\"hi\"}"),
        ),
        ("POST", "/api/terms/abcd1234/enter", Some("{}")),
        (
            "POST",
            "/api/terms/abcd1234/keys",
            Some("{\"keys\":[\"Enter\"]}"),
        ),
        ("POST", "/api/terms/abcd1234/kill", None),
        (
            "POST",
            "/api/terms/abcd1234/take-size",
            Some("{\"cols\":80,\"rows\":24}"),
        ),
        ("GET", "/api/terms/abcd1234/read", None),
        ("GET", "/api/terms/abcd1234/history", None),
        ("GET", "/api/terms/abcd1234/grid", None),
        ("POST", "/api/terms/abcd1234/release-size", Some("{}")),
        (
            "POST",
            "/api/terms/abcd1234/resize",
            Some("{\"cols\":80,\"rows\":24}"),
        ),
        ("POST", "/api/terms/abcd1234/viewer-close", Some("{}")),
        ("PATCH", "/api/terms/abcd1234", Some("{\"pinned\":true}")),
        ("POST", "/api/terms/search", Some("{\"text\":\"needle\"}")),
        (
            "POST",
            "/api/terms/search/past",
            Some("{\"text\":\"needle\"}"),
        ),
        (
            "POST",
            "/api/terms/order",
            Some("{\"term\":\"a1\",\"before\":\"b1\",\"rows\":[]}"),
        ),
        (
            "POST",
            "/api/terms/order/automatic",
            Some("{\"blocks\":[\"project:p\"]}"),
        ),
        ("GET", "/api/terms/turns", None),
        (
            "POST",
            "/api/terms/turns/abcd1234",
            Some("{\"act\":\"stop\"}"),
        ),
        ("GET", "/api/terms/typed?ids=abcd1234", None),
        ("GET", "/api/terms/move/s1", None),
        ("GET", "/api/terms/restart", None),
        ("GET", "/api/terms/restart/abcd1234", None),
        ("POST", "/api/terms/restart/reopen", Some("{}")),
        ("POST", "/api/terms/restart/go-on", Some("{}")),
        ("POST", "/api/terms/restart/done", None),
        ("PUT", "/api/terms/restart/auto", Some("{\"on\":true}")),
        ("POST", "/api/terms/move/s1", Some("{\"seen\":\"m1\"}")),
        (
            "DELETE",
            "/api/terms/abcd1234/files/0123456789ab-a.md",
            None,
        ),
    ];
    for (m, path, body) in routes {
        let mut req = match m {
            "GET" => c.get(format!("{}{}", base_url(addr), path)),
            "DELETE" => c.delete(format!("{}{}", base_url(addr), path)),
            "PATCH" => c.patch(format!("{}{}", base_url(addr), path)),
            "PUT" => c.put(format!("{}{}", base_url(addr), path)),
            _ => c.post(format!("{}{}", base_url(addr), path)),
        }
        .header("Origin", origin.clone())
        .header("x-kb-intent", "terminal");
        if let Some(b) = body {
            req = req
                .header("Content-Type", "application/json")
                .body(b.to_string());
        }
        let resp = req.send().await.expect("request");
        assert_eq!(resp.status().as_u16(), 404, "{m} {path}");
        assert!(
            resp.headers().get("content-type").is_none(),
            "{m} {path} must be bodiless (no content-type)"
        );
        assert_eq!(
            resp.headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-store"),
            "{m} {path} must carry Cache-Control: no-store"
        );
        let (status, text) = body_text(resp).await;
        assert_eq!(status, 404);
        assert!(text.is_empty(), "{m} {path} must be bodiless, got: {text}");
    }
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        0,
        "a disabled daemon must never dial the runner"
    );
}

fn patch_meta(
    c: &reqwest::Client,
    addr: std::net::SocketAddr,
    id: &str,
    body: &str,
) -> reqwest::RequestBuilder {
    c.patch(format!("{}/api/terms/{id}", base_url(addr)))
        .header("Content-Type", "application/json")
        .body(body.to_string())
}

/// PATCH as the web app sends it: the page's own Origin and the intent.
async fn set_meta(addr: std::net::SocketAddr, id: &str, body: &str) -> reqwest::Response {
    patch_meta(&client(), addr, id, body)
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap()
}

/// The gate row of `PATCH /api/terms/{id}`: every refusal of the other
/// terminal writes, before the runner is dialled.
#[tokio::test]
async fn meta_route_gate_refusals_never_dial_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let c = client();
    let own = origin_header(addr);
    let token = format!("Bearer {FIXTURE_TOKEN}");
    // (Origin, intent, Authorization, the refusal)
    let cases = [
        (Some(own.as_str()), None, None, "terminal-intent-required"),
        (
            Some(own.as_str()),
            Some("nope"),
            None,
            "terminal-intent-required",
        ),
        (None, Some("terminal"), None, "terminal-origin-refused"),
        (
            // A write from a foreign origin stops at the daemon's own guard, before the terminal gate.
            Some("https://evil.example"),
            Some("terminal"),
            None,
            "urn:kb:errors:origin-refused",
        ),
        (
            Some("http://x.artifacts.localhost"),
            Some("terminal"),
            None,
            "origin-refused",
        ),
        (
            Some(own.as_str()),
            Some("terminal"),
            Some(token.as_str()),
            "terminal-token-refused",
        ),
    ];
    for (origin, intent, auth, refusal) in cases {
        let mut req = patch_meta(&c, addr, TERM_ID, "{\"label\":\"x\"}");
        for (name, value) in [
            ("Origin", origin),
            ("x-kb-intent", intent),
            ("Authorization", auth),
        ] {
            if let Some(value) = value {
                req = req.header(name, value);
            }
        }
        let resp = req.send().await.unwrap();
        assert_eq!(
            resp.status().as_u16(),
            403,
            "{origin:?} {intent:?} {refusal}"
        );
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, refusal);
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn meta_route_refuses_a_bad_request_before_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    for (id, body) in [
        ("BAD_ID", "{\"pinned\":true}"),
        (TERM_ID, ""),
        (TERM_ID, "{}"),
        (TERM_ID, "[]"),
        (TERM_ID, "{\"pinned\":null}"),
        (TERM_ID, "{\"pinned\":\"yes\"}"),
        (TERM_ID, "{\"label\":7}"),
        (TERM_ID, "{\"label\":\"x\",\"title\":\"y\"}"),
    ] {
        let resp = set_meta(addr, id, body).await;
        assert_eq!(resp.status().as_u16(), 400, "{id} {body}");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

/// What was sent reaches the runner as one op: an absent key stays absent,
/// `null` is the empty label that clears it, and the text is not touched on
/// the way. The answer is the runner's.
#[tokio::test]
async fn meta_route_relays_exactly_what_was_sent() {
    let mut replies = std::collections::HashMap::new();
    replies.insert(
        "set_meta".to_string(),
        ok_reply("{\"label\":\"kept\",\"pinned\":true}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let text = " #{pane_pid} #(id); \"q\"\t";
    let cases = [
        (
            serde_json::json!({"label": text, "pinned": true}),
            serde_json::json!({"op": "set_meta", "id": TERM_ID, "label": text, "pinned": true}),
        ),
        (
            serde_json::json!({"label": null}),
            serde_json::json!({"op": "set_meta", "id": TERM_ID, "label": ""}),
        ),
        (
            serde_json::json!({"pinned": false}),
            serde_json::json!({"op": "set_meta", "id": TERM_ID, "pinned": false}),
        ),
    ];
    for (body, want) in cases {
        let resp = set_meta(addr, TERM_ID, &body.to_string()).await;
        assert_eq!(resp.status().as_u16(), 200, "{body}");
        assert_eq!(resp.headers()["cache-control"], "no-store");
        let answer: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(
            answer,
            serde_json::json!({"label": "kept", "pinned": true}),
            "{body}"
        );
        assert_eq!(fake.reqs.lock().unwrap().last(), Some(&want));
    }
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        3,
        "one runner call per write"
    );
}

#[tokio::test]
async fn meta_route_maps_an_unknown_terminal_and_an_older_runner() {
    let too_old = "bad request: unknown variant `set_meta`, expected one of `list`, `launch`";
    let other = "bad request: unknown variant `zzz`, expected one of `list`";
    for (reply, status, urn) in [
        (
            err_reply("not-found", "no session abcd1234"),
            404,
            "urn:kb:errors:terminal-not-found",
        ),
        (
            err_reply("bad-request", too_old),
            409,
            "urn:kb:errors:terminal-runner-too-old",
        ),
        (
            err_reply("bad-request", other),
            400,
            "urn:kb:errors:bad-request",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let replies = [("set_meta".to_string(), reply.clone())].into();
        let fake = spawn_fake(tmp.path(), replies);
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let resp = set_meta(addr, TERM_ID, "{\"label\":\"x\"}").await;
        assert_eq!(resp.status().as_u16(), status, "{reply}");
        let problem: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(problem["type"], urn, "{reply}");
    }
}

fn put_look(addr: std::net::SocketAddr, id: &str, body: &str) -> reqwest::RequestBuilder {
    client()
        .put(format!("{}/api/terms/{id}/look", base_url(addr)))
        .header("Content-Type", "application/json")
        .body(body.to_string())
}

/// The four routes that take a conversation to another way of it, and the launch
/// that opens one: each with a whole request, for a caller that may.
const WAYS: [(&str, &str, &str); 5] = [
    (
        "GET",
        "/api/terms/way?session_id=s1&turn_id=t-0123456789ab",
        "",
    ),
    ("GET", "/api/terms/abcd1234/way", ""),
    (
        "POST",
        "/api/terms/abcd1234/go-back",
        r#"{"session_id":"s1","turn_id":"t-0123456789ab","request":"press-0001"}"#,
    ),
    (
        "POST",
        "/api/terms/abcd1234/return",
        r#"{"session_id":"s0","request":"press-0001"}"#,
    ),
    (
        "POST",
        "/api/terms",
        r#"{"harness":"omp","way_from":{"session_id":"s1","turn_id":"t-0123456789ab","request":"press-0001"}}"#,
    ),
];

fn ask_way(
    addr: std::net::SocketAddr,
    (method, path, body): (&str, &str, &str),
) -> reqwest::RequestBuilder {
    client()
        .request(method.parse().unwrap(), format!("{}{path}", base_url(addr)))
        .header("Content-Type", "application/json")
        .body(body.to_string())
}

// invariant:4 another way of a conversation is made by the operator alone: a token
// caller, a page of an artifact and one without intent never reach the runner
#[tokio::test]
async fn way_route_refusals_never_dial_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let own = origin_header(addr);
    let token = format!("Bearer {FIXTURE_TOKEN}");
    let artifact = "http://x.artifacts.localhost";
    for route in WAYS {
        for headers in [
            vec![("Origin", own.as_str())],
            vec![("Origin", artifact), ("x-kb-intent", "terminal")],
            vec![
                ("Origin", own.as_str()),
                ("x-kb-intent", "terminal"),
                ("Authorization", token.as_str()),
            ],
            // Through a proxy, by nobody kb knows.
            vec![
                ("Origin", own.as_str()),
                ("x-kb-intent", "terminal"),
                ("X-Forwarded-For", "203.0.113.7"),
            ],
        ] {
            let mut req = ask_way(addr, route);
            for (name, value) in &headers {
                req = req.header(*name, *value);
            }
            let status = req.send().await.unwrap().status().as_u16();
            assert!(
                matches!(status, 401 | 403),
                "{route:?} {headers:?} {status}"
            );
        }
    }
    for (method, path, body) in [
        ("GET", "/api/terms/way?session_id=a%20b", ""),
        ("GET", "/api/terms/way?session_id=s1&turn_id=3", ""),
        ("GET", "/api/terms/BAD_ID/way", ""),
        ("POST", "/api/terms/BAD_ID/go-back", WAYS[2].2),
        ("POST", "/api/terms/abcd1234/go-back", WAYS[3].2),
        (
            "POST",
            "/api/terms/abcd1234/return",
            "{\"session_id\":\"s0\"}",
        ),
    ] {
        let resp = ask_way(addr, (method, path, body))
            .header("Origin", own.as_str())
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{path} {body}");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn way_routes_are_not_there_while_the_terminals_are_off() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(TerminalSection::default(), &fake, false).await;
    for route in WAYS {
        let req = ask_way(addr, route)
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal");
        assert_eq!(
            req.send().await.unwrap().status().as_u16(),
            404,
            "{route:?}"
        );
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

/// The gate row of `PUT /api/terms/{id}/look`, then what it refuses itself. The
/// runner is dialled for none of it.
#[tokio::test]
async fn look_route_refusals_never_dial_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let own = origin_header(addr);
    let token = format!("Bearer {FIXTURE_TOKEN}");
    let light = "{\"look\":\"light\"}";
    for (headers, refusal) in [
        (vec![("Origin", own.as_str())], "terminal-intent-required"),
        (vec![("x-kb-intent", "terminal")], "terminal-origin-refused"),
        (
            vec![
                ("Origin", "http://x.artifacts.localhost"),
                ("x-kb-intent", "terminal"),
            ],
            "origin-refused",
        ),
        (
            vec![
                ("Origin", own.as_str()),
                ("x-kb-intent", "terminal"),
                ("Authorization", token.as_str()),
            ],
            "terminal-token-refused",
        ),
    ] {
        let mut req = put_look(addr, TERM_ID, light);
        for (name, value) in headers {
            req = req.header(name, value);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{refusal}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, refusal);
    }
    for (id, body) in [
        ("BAD_ID", light),
        (TERM_ID, ""),
        (TERM_ID, "{}"),
        (TERM_ID, "{\"look\":\"sepia\"}"),
        (TERM_ID, "{\"look\":\"dark\",\"bg\":\"black\"}"),
    ] {
        let resp = put_look(addr, id, body)
            .header("Origin", own.as_str())
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{id} {body}");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

/// One request is one runner op with the word alone, and the answer is the
/// runner's; a runner from before it is a typed refusal.
#[tokio::test]
async fn look_route_relays_the_word_and_names_an_older_runner() {
    let too_old = "bad request: unknown variant `set_look`, expected one of `list`, `launch`";
    for (reply, status, want) in [
        (
            ok_reply("{\"look\":\"dark\",\"changed\":false}"),
            200,
            serde_json::json!({"look": "dark", "changed": false}),
        ),
        (
            err_reply("not-found", "no session abcd1234"),
            404,
            serde_json::json!("urn:kb:errors:terminal-not-found"),
        ),
        (
            err_reply("bad-request", too_old),
            409,
            serde_json::json!("urn:kb:errors:terminal-runner-too-old"),
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let replies = [("set_look".to_string(), reply)].into();
        let fake = spawn_fake(tmp.path(), replies);
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let resp = put_look(addr, TERM_ID, "{\"look\":\"dark\"}")
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), status);
        assert_eq!(resp.headers()["cache-control"], "no-store");
        let answer: serde_json::Value = resp.json().await.unwrap();
        let got = if status == 200 {
            &answer
        } else {
            &answer["type"]
        };
        assert_eq!(*got, want);
        assert_eq!(
            fake.reqs.lock().unwrap().as_slice(),
            [serde_json::json!({"op": "set_look", "id": TERM_ID, "look": "dark"})]
        );
    }
}

/// The pages read the list again once per change of the look, and not for a
/// look that was there already.
#[tokio::test]
async fn look_route_emits_only_for_a_change() {
    let mut last = Vec::new();
    for changed in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let mut replies = std::collections::HashMap::new();
        let look = format!("{{\"look\":\"light\",\"changed\":{changed}}}");
        replies.insert("set_look".to_string(), ok_reply(&look));
        let meta = "{\"label\":\"x\",\"pinned\":false}";
        replies.insert("set_meta".to_string(), ok_reply(meta));
        let fake = spawn_fake(tmp.path(), replies);
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let mut stream = client()
            .get(format!("{}/api/events?types=term.state", base_url(addr)))
            .send()
            .await
            .unwrap();
        assert_eq!(stream.status().as_u16(), 200);
        let resp = put_look(addr, TERM_ID, "{\"look\":\"light\"}")
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        // A write that always emits closes the window.
        let end = set_meta(addr, "efgh5678", "{\"label\":\"x\"}").await;
        assert_eq!(end.status().as_u16(), 200);
        let mut raw = String::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
        while !(raw.contains("efgh5678") && raw.ends_with("\n\n")) {
            match tokio::time::timeout_at(deadline, stream.chunk()).await {
                Ok(Ok(Some(b))) => raw.push_str(&String::from_utf8_lossy(&b)),
                other => panic!("the stream ended early ({other:?}): {raw}"),
            }
        }
        last.push(raw.contains(TERM_ID));
    }
    assert_eq!(last, [false, true]);
}

/// One accepted write is one `term.state` (the event every page reads the
/// terminals list again on), and it carries no label; a refused one is none.
#[tokio::test]
async fn meta_route_emits_one_text_free_event_per_accepted_write() {
    const LABEL: &str = "synthetic-label-sentinel";
    let mut replies = std::collections::HashMap::new();
    replies.insert(
        "set_meta".to_string(),
        ok_reply(&format!("{{\"label\":\"{LABEL}\",\"pinned\":false}}")),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let mut stream = client()
        .get(format!(
            "{}/api/events?types=term.created,term.ended,term.state",
            base_url(addr)
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status().as_u16(), 200);
    let refused = set_meta(addr, TERM_ID, "{}").await;
    assert_eq!(refused.status().as_u16(), 400);
    for id in [TERM_ID, "efgh5678"] {
        let body = format!("{{\"label\":\"{LABEL}\"}}");
        assert_eq!(set_meta(addr, id, &body).await.status().as_u16(), 200);
    }
    // Read until the second write's event: whatever came before it is all
    // that the refused and the first write emitted.
    let mut raw = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while !(raw.contains("efgh5678") && raw.ends_with("\n\n")) {
        match tokio::time::timeout_at(deadline, stream.chunk()).await {
            Ok(Ok(Some(b))) => raw.push_str(&String::from_utf8_lossy(&b)),
            other => panic!("the stream ended early ({other:?}): {raw}"),
        }
    }
    assert!(!raw.contains(LABEL), "no label on an event: {raw}");
    let payloads: Vec<serde_json::Value> = raw
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<serde_json::Value>(data.trim()).ok())
        .map(|event| event["payload"].clone())
        .filter(|payload| payload["state"].is_string())
        .collect();
    assert_eq!(
        payloads,
        [
            serde_json::json!({"id": TERM_ID, "state": "live"}),
            serde_json::json!({"id": "efgh5678", "state": "live"}),
        ],
        "{raw}"
    );
}

/// The list relays the label, the pin and the title a runner reports, and
/// adds none of the three to the row of a runner that does not.
#[tokio::test]
async fn the_list_relays_label_pin_and_title_and_never_invents_them() {
    let mut known: serde_json::Value =
        serde_json::from_str(&list_reply(&[TERM_ID, "efgh5678"])).unwrap();
    known["data"][0]["label"] = "release".into();
    known["data"][0]["pinned"] = false.into();
    known["data"][0]["title"] = serde_json::Value::Null;
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), known.to_string());
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let resp = client()
        .get(format!("{}/api/terms", base_url(addr)))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    let row = v["terms"][0].as_object().unwrap();
    assert_eq!(row["label"], "release");
    assert_eq!(row["pinned"], false);
    assert_eq!(row.get("title"), Some(&serde_json::Value::Null));
    let older = v["terms"][1].as_object().unwrap();
    for key in ["label", "pinned", "title"] {
        assert!(older.get(key).is_none(), "{key} must stay absent");
    }
}

/// A same-origin browser `fetch()` GET carries no `Origin`. With the
/// intent header it is admitted on every GET route (FUTERMGET); without
/// it, it is refused with the intent refusal and never dials the runner.
#[tokio::test]
async fn absent_origin_with_intent_is_admitted_on_get() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[TERM_ID]));
    replies.insert("read".to_string(), ok_reply("{\"text\":\"\"}"));
    replies.insert("history".to_string(), ok_reply("{\"text\":\"\"}"));
    replies.insert(
        "grid".to_string(),
        ok_reply("{\"cols\":80,\"rows\":24,\"owner\":null}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    for suffix in ["", "/abcd1234/read", "/abcd1234/history", "/abcd1234/grid"] {
        let resp = c
            .get(format!("{}/api/terms{suffix}", base_url(addr)))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200, "GET {suffix}, no Origin");
    }
    let before = fake.conns.load(Ordering::SeqCst);
    assert_eq!(before, 4, "each admitted GET dialled the runner once");
    let resp = c
        .get(format!("{}/api/terms", base_url(addr)))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-intent-required");
    assert_eq!(fake.conns.load(Ordering::SeqCst), before);
}

/// The GET gate table (FUTERMGET), for every GET route: what a browser's
/// same-origin read sends is admitted; every other shape is refused
/// before the runner is dialled.
#[tokio::test]
async fn get_gate_table_over_every_get_route() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[TERM_ID]));
    replies.insert("read".to_string(), ok_reply("{\"text\":\"\"}"));
    replies.insert("history".to_string(), ok_reply("{\"text\":\"\"}"));
    replies.insert(
        "grid".to_string(),
        ok_reply("{\"cols\":80,\"rows\":24,\"owner\":null}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let c = client();
    let own = origin_header(addr);
    let get = |suffix: &str| c.get(format!("{}/api/terms{suffix}", base_url(addr)));
    for suffix in ["", "/abcd1234/read", "/abcd1234/history", "/abcd1234/grid"] {
        // Allowed: absent Origin + intent + same-origin / none / no fetch metadata.
        for site in [Some("same-origin"), Some("none"), None] {
            let mut req = get(suffix).header("x-kb-intent", "terminal");
            if let Some(v) = site {
                req = req.header("sec-fetch-site", v);
            }
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 200, "{suffix} site {site:?}");
        }
        // Allowed: the exact own Origin too.
        let resp = get(suffix)
            .header("x-kb-intent", "terminal")
            .header("Origin", own.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200, "{suffix} own origin");
    }
    let admitted = fake.conns.load(Ordering::SeqCst);
    // 4 suffixes x 4 admitted GETs; the pings behind the list reads are not counted.
    assert_eq!(admitted, 16);

    for suffix in ["", "/abcd1234/read", "/abcd1234/history", "/abcd1234/grid"] {
        // Refused: no intent (with and without an Origin).
        for origin in [None, Some(own.clone())] {
            let mut req = get(suffix);
            if let Some(o) = origin {
                req = req.header("Origin", o);
            }
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 403, "{suffix} no intent");
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "terminal-intent-required");
        }
        // Refused: cross-site and same-site fetch metadata.
        for site in ["cross-site", "same-site"] {
            let resp = get(suffix)
                .header("x-kb-intent", "terminal")
                .header("sec-fetch-site", site)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status().as_u16(), 403, "{suffix} site {site}");
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "terminal-origin-refused");
        }
        // Refused: a present wrong Origin (an artifact subdomain, a foreign host).
        for origin in ["http://x.artifacts.localhost", "https://evil.example"] {
            let resp = get(suffix)
                .header("x-kb-intent", "terminal")
                .header("Origin", origin)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status().as_u16(), 403, "{suffix} origin {origin}");
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "terminal-origin-refused");
        }
        // Refused: a token caller (the default refuses them).
        let resp = get(suffix)
            .header("x-kb-intent", "terminal")
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{suffix} token caller");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-token-refused");
    }
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        admitted,
        "no refused GET may dial the runner"
    );

    // The POST gate is unchanged: an absent Origin still fails closed.
    let resp = c
        .post(format!("{}/api/terms/abcd1234/kill", base_url(addr)))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-origin-refused");
}

#[tokio::test]
async fn artifact_subdomain_and_foreign_origins_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    for origin in [
        "https://evil.example",
        "http://x.artifacts.localhost",
        "http://localhost:9999",
    ] {
        let resp = c
            .get(format!("{}/api/terms", base_url(addr)))
            .header("Origin", origin)
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "origin {origin}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-origin-refused");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn same_origin_host_is_accepted() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[TERM_ID]));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    // reqwest sends Origin exactly equal to the Host it dials.
    let resp = c
        .get(format!("{}/api/terms", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let (_s, text) = body_text(resp).await;
    assert!(text.contains(TERM_ID), "must relay the list: {text}");
}

#[tokio::test]
async fn post_without_intent_header_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    for intent in [None, Some("nope")] {
        let mut req = c
            .post(format!("{}/api/terms/abcd1234/kill", base_url(addr)))
            .header("Origin", origin_header(addr));
        if let Some(v) = intent {
            req = req.header("x-kb-intent", v);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "intent {intent:?}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-intent-required");
    }
    // `Terminal` (case-insensitive) passes the gate — the kill is
    // relayed to the fake (which answers not_found → 404).
    let resp = c
        .post(format!("{}/api/terms/abcd1234/kill", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "Terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        1,
        "Terminal must reach the runner"
    );
}

/// Every mutating terms route must demand `X-Kb-Intent: terminal` and an
/// Origin; every GET must demand the intent header and refuse a wrong
/// Origin. A handler that skipped its gate would let one through and open
/// the runner.
#[tokio::test]
async fn every_terms_route_enforces_intent_and_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let posts: Vec<(&str, &str)> = vec![
        ("", "{\"harness\":\"omp\",\"cwd\":\"/work/proj\"}"),
        ("/abcd1234/ticket", "{}"),
        ("/abcd1234/paste", "{\"text\":\"hi\"}"),
        ("/abcd1234/enter", "{}"),
        ("/abcd1234/keys", "{\"keys\":[\"Enter\"]}"),
        ("/abcd1234/kill", "{}"),
        ("/abcd1234/take-size", "{\"cols\":80,\"rows\":24}"),
        ("/abcd1234/release-size", "{}"),
        ("/abcd1234/resize", "{\"cols\":80,\"rows\":24}"),
        ("/abcd1234/viewer-close", "{}"),
        ("/search", "{\"text\":\"needle\"}"),
        ("/search/past", "{\"text\":\"needle\"}"),
        ("/turns/abcd1234", "{\"act\":\"stop\"}"),
        ("/move/s1", "{\"seen\":\"m1\"}"),
        (
            "/files/keep",
            "{\"session_id\":\"s\",\"path\":\"docs/a.md\"}",
        ),
    ];
    for (suffix, body) in &posts {
        for intent in [None, Some("nope")] {
            let mut req = c
                .post(format!("{}/api/terms{suffix}", base_url(addr)))
                .header("Origin", origin_header(addr))
                .header("Content-Type", "application/json")
                .body(body.to_string());
            if let Some(v) = intent {
                req = req.header("x-kb-intent", v);
            }
            let resp = req.send().await.unwrap();
            assert_eq!(
                resp.status().as_u16(),
                403,
                "POST {suffix} intent {intent:?}"
            );
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "terminal-intent-required");
        }
        // No Origin at all, even with the intent header: refused.
        let resp = c
            .post(format!("{}/api/terms{suffix}", base_url(addr)))
            .header("x-kb-intent", "terminal")
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "POST {suffix} without Origin");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-origin-refused");
    }
    for suffix in ["", "/abcd1234/read", "/abcd1234/history", "/abcd1234/grid"] {
        // GETs: no intent is refused (a same-origin read sends the
        // intent header but no Origin; see `get_gate_table_over_every_get_route`).
        let resp = c
            .get(format!("{}/api/terms{suffix}", base_url(addr)))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "GET {suffix} without intent");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-intent-required");
        // A present wrong Origin is refused even with the intent header.
        let resp = c
            .get(format!("{}/api/terms{suffix}", base_url(addr)))
            .header("x-kb-intent", "terminal")
            .header("Origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "GET {suffix} wrong Origin");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-origin-refused");
    }
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        0,
        "a refused request must never dial the runner"
    );
}

#[tokio::test]
async fn get_routes_need_the_intent_header() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[TERM_ID]));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let resp = c
        .get(format!("{}/api/terms", base_url(addr)))
        .header("Origin", origin_header(addr))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-intent-required");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn loopback_caller_without_origin_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    // A loopback peer (this process) sending nothing: the auth
    // bypass admits it, but the gate refuses it — no bypass.
    let c = client();
    let resp = c
        .post(format!("{}/api/terms/abcd1234/kill", base_url(addr)))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-origin-refused");
}

#[tokio::test]
async fn legacy_token_callers_are_refused_by_default_and_allowed_when_configured() {
    // Default: refuse.
    {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), Default::default());
        let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
        let c = client();
        let resp = c
            .post(format!("{}/api/terms/abcd1234/kill", base_url(addr)))
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403);
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-token-refused");
        assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
    }
    // Configured off: the gate passes (the runner answers not_found).
    {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), Default::default());
        let t = TerminalSection {
            refuse_token_callers: Some(false),
            ..enabled_terminal()
        };
        let (_tmp, addr) = boot(t, &fake, true).await;
        let c = client();
        let resp = c
            .post(format!("{}/api/terms/abcd1234/kill", base_url(addr)))
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 404);
        assert_eq!(fake.conns.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn ticket_mint_returns_hex_and_is_unique_per_call() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[TERM_ID]));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let mut tickets = Vec::new();
    for _ in 0..2 {
        let resp = c
            .post(format!("{}/api/terms/{TERM_ID}/ticket", base_url(addr)))
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .header("Content-Type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let (_s, text) = body_text(resp).await;
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let ticket = v["ticket"].as_str().unwrap().to_string();
        assert_eq!(ticket.len(), 32);
        assert!(ticket
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit()));
        assert_eq!(v["expires_in"], 30);
        assert_eq!(v["term"], TERM_ID);
        tickets.push(ticket);
    }
    assert_ne!(tickets[0], tickets[1], "every mint must be distinct");
}

#[tokio::test]
async fn ticket_is_not_minted_for_an_unknown_terminal() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&["efgh5678"]));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let resp = c
        .post(format!("{}/api/terms/{TERM_ID}/ticket", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
}

#[tokio::test]
async fn terminal_id_charset_is_enforced_before_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    // Over the 32-char unified grammar, so a runner connection must never open.
    for id in ["..%2Fx", "A1", "a".repeat(33).as_str(), "a%20b"] {
        let resp = c
            .post(format!("{}/api/terms/{id}/kill", base_url(addr)))
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400, "id {id}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "bad-request");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0, "0 runner connections");
}

#[tokio::test]
async fn launch_rejects_unknown_harness_and_bad_cwd() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    replies.insert(
        "launch".to_string(),
        ok_reply("{\"id\":\"abcd1234\",\"harness\":\"omp\"}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let launch = |body: String| {
        c.post(format!("{}/api/terms", base_url(addr)))
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .header("Content-Type", "application/json")
            .body(body)
    };
    for body in [
        "{\"harness\":\"emacs\",\"cwd\":\"/work/proj\"}".to_string(),
        // kimi support was removed: a launch naming it is an unknown harness.
        "{\"harness\":\"kimi\",\"cwd\":\"/work/proj\"}".to_string(),
        "{\"harness\":\"omp\",\"cwd\":\"rel/path\"}".to_string(),
        "{\"harness\":\"omp\",\"cwd\":\"/work/proj\",\"resume_sid\":\"bad\\u0000sid\"}".to_string(),
        "{\"harness\":\"omp\",\"cwd\":\"/work/proj\",\"unknown\":1}".to_string(),
    ] {
        let resp = launch(body.clone()).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 400, "body {body}");
    }
    // The refusal names the problem, not just the status.
    let resp = launch("{\"harness\":\"kimi\",\"cwd\":\"/work/proj\"}".to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    let problem: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(problem["detail"], "unknown harness", "{problem}");
    assert_eq!(problem["status"], 400, "{problem}");
    // All five harnesses are accepted.
    for h in ["claude", "codex", "opencode", "grok", "omp"] {
        let resp = launch(format!("{{\"harness\":\"{h}\",\"cwd\":\"/work/proj\"}}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 201, "harness {h}");
    }
}

/// POST `/api/terms` with the SPA's operator-intent headers.
async fn post_launch(
    c: &reqwest::Client,
    addr: std::net::SocketAddr,
    body: &str,
) -> reqwest::Response {
    c.post(format!("{}/api/terms", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn handoff_launch_forwards_handoff_from_to_the_runner() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    replies.insert(
        "launch".to_string(),
        ok_reply("{\"id\":\"abcd1234\",\"harness\":\"claude\"}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let resp = post_launch(
        &c,
        addr,
        "{\"harness\":\"claude\",\"cwd\":\"/work/proj\",\"handoff_from\":\"019e-abc_1.2:x\"}",
    )
    .await;
    assert_eq!(resp.status().as_u16(), 201);
    // HUBGUARD: the cap pre-check `list` precedes the launch.
    let reqs: Vec<serde_json::Value> = fake
        .reqs
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r["op"] == "launch")
        .cloned()
        .collect();
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    assert_eq!(
        reqs[0],
        serde_json::json!({
            "op": "launch", "harness": "claude", "argv": null, "resume_sid": null,
            "cwd": "/work/proj", "cols": null, "rows": null, "env": null,
            "exit_keys": null, "handoff_from": "019e-abc_1.2:x",
        })
    );
    // The omp target is accepted too.
    let resp = post_launch(
        &c,
        addr,
        "{\"harness\":\"omp\",\"cwd\":\"/work/proj\",\"handoff_from\":\"sid-1\"}",
    )
    .await;
    assert_eq!(resp.status().as_u16(), 201);
}

#[tokio::test]
async fn handoff_launch_without_handoff_from_forwards_no_key() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    replies.insert(
        "launch".to_string(),
        ok_reply("{\"id\":\"abcd1234\",\"harness\":\"claude\"}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let resp = post_launch(&c, addr, "{\"harness\":\"claude\",\"cwd\":\"/work/proj\"}").await;
    assert_eq!(resp.status().as_u16(), 201);
    let reqs: Vec<serde_json::Value> = fake
        .reqs
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r["op"] == "launch")
        .cloned()
        .collect();
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    assert!(
        reqs[0].get("handoff_from").is_none(),
        "no handoff_from key expected: {}",
        reqs[0]
    );
}

#[tokio::test]
async fn handoff_launch_validation_rejects_before_the_runner() {
    let mut replies = std::collections::HashMap::new();
    replies.insert(
        "launch".to_string(),
        ok_reply("{\"id\":\"abcd1234\",\"harness\":\"claude\"}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let too_long = format!(
        "{{\"harness\":\"claude\",\"cwd\":\"/work/proj\",\"handoff_from\":\"{}\"}}",
        "a".repeat(129)
    );
    for body in [
        // Only claude/omp are handoff targets.
        "{\"harness\":\"codex\",\"cwd\":\"/work/proj\",\"handoff_from\":\"sid-1\"}".to_string(),
        // Mutually exclusive with resume_sid.
        "{\"harness\":\"claude\",\"cwd\":\"/work/proj\",\"handoff_from\":\"sid-1\",\"resume_sid\":\"other\"}"
            .to_string(),
        // cwd is required ...
        "{\"harness\":\"claude\",\"handoff_from\":\"sid-1\"}".to_string(),
        // ... and absolute.
        "{\"harness\":\"claude\",\"cwd\":\"rel/path\",\"handoff_from\":\"sid-1\"}".to_string(),
        // Not a plain token.
        "{\"harness\":\"claude\",\"cwd\":\"/work/proj\",\"handoff_from\":\"a b\"}".to_string(),
        "{\"harness\":\"claude\",\"cwd\":\"/work/proj\",\"handoff_from\":\"a;rm -rf\"}"
            .to_string(),
        "{\"harness\":\"claude\",\"cwd\":\"/work/proj\",\"handoff_from\":\"-rf\"}".to_string(),
        "{\"harness\":\"claude\",\"cwd\":\"/work/proj\",\"handoff_from\":\"../x\"}".to_string(),
        "{\"harness\":\"claude\",\"cwd\":\"/work/proj\",\"handoff_from\":\"\"}".to_string(),
        too_long,
    ] {
        let resp = post_launch(&c, addr, &body).await;
        assert_eq!(resp.status().as_u16(), 400, "body {body}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "bad-request");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0, "0 runner connections");
}

#[tokio::test]
async fn paste_over_32kib_is_413_and_unknown_field_is_400() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    // > 32 KiB decoded → 413.
    let big = "a".repeat(33 * 1024);
    let body = format!("{{\"text\":\"{big}\"}}");
    let resp = c
        .post(format!("{}/api/terms/{TERM_ID}/paste", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 413);
    // Unknown field → 400.
    let resp = c
        .post(format!("{}/api/terms/{TERM_ID}/paste", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body("{\"text\":\"hi\",\"unknown\":1}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "bad-request");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn runner_errors_map_to_statuses() {
    async fn run(code: &str, want: u16) {
        let mut replies = std::collections::HashMap::new();
        replies.insert(
            "kill".to_string(),
            format!("{{\"status\":\"err\",\"code\":\"{code}\",\"message\":\"synthetic {code}\"}}"),
        );
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), replies);
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let c = client();
        let resp = c
            .post(format!("{}/api/terms/{TERM_ID}/kill", base_url(addr)))
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), want, "code {code}");
    }
    run("blocked", 409).await;
    run("multi-line-refused", 422).await;
    run("grid-owned", 409).await;
    run("paste-only", 409).await;
    run("not-found", 404).await;
    run("no-session", 404).await;
    run("no-viewer", 404).await;
    run("bad-request", 400).await;
    run("invalid-id", 400).await;
    run("too-large", 413).await;
    run("tap-timeout", 503).await;
    run("internal", 502).await;
    run("weird_code", 502).await;

    // Socket absent → 503, body does not contain the socket path.
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("absent.sock");
    let fake = FakeRunner {
        conns: Arc::new(AtomicUsize::new(0)),
        reqs: Arc::new(Mutex::new(Vec::new())),
        socket: missing.clone(),
    };
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let resp = c
        .post(format!("{}/api/terms/{TERM_ID}/kill", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 503);
    let (_s, text) = body_text(resp).await;
    assert!(!text.contains(&missing.to_string_lossy().into_owned()));
    assert_problem(&text, "terminal-runner-unavailable");

    // Malformed (unparseable) reply from a reachable runner → 502
    // `terminal-bad-reply`, spec §5 "anything else → 502" (only
    // unreachable/timeout is 503).
    let mut replies = std::collections::HashMap::new();
    replies.insert("kill".to_string(), "not json at all".to_string());
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let resp = c
        .post(format!("{}/api/terms/{TERM_ID}/kill", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 502);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-bad-reply");
}

// ===== FXINTRUN integration fix-up: viewer lifecycle, composer guard,
// payload shapes, paste boundary, and the grid/viewer routes. =====

/// A stateful fake runner: `viewer_open`/`viewer_close` track
/// registered viewers; `paste`/`enter`/`keys` refuse with `no-viewer`
/// unless the viewer is registered; a paste starting with `/` or `@`
/// sets the session's `paste_only` flag until a keys/enter clears it;
/// `enter` with `from_composer: true` while `paste_only` is set
/// answers `paste-only`. This reproduces the runner's T9 behaviour
/// so the HTTP relay's lazy viewer open and composer flag are pinned
/// end-to-end.
fn spawn_fake_stateful(dir: &std::path::Path) -> FakeRunner {
    use std::collections::HashSet;
    let sock = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let reqs: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let counter = conns.clone();
    let sink = reqs.clone();
    #[derive(Default)]
    struct State {
        viewers: HashSet<(String, String)>,
        paste_only: HashSet<String>,
    }
    let state = Arc::new(Mutex::new(State::default()));
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => return,
            };
            counter.fetch_add(1, Ordering::SeqCst);
            let sink = sink.clone();
            let state = state.clone();
            tokio::spawn(async move {
                let mut line = String::new();
                let mut reader = tokio::io::BufReader::new(stream);
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let parsed: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                let op = parsed
                    .get("op")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                sink.lock().unwrap().push(parsed.clone());
                let reply = {
                    let mut st = state.lock().unwrap();
                    match op.as_str() {
                        "list" => list_reply(&[TERM_ID]),
                        "viewer_open" => {
                            let id = parsed["id"].as_str().unwrap_or_default().to_string();
                            let viewer = parsed["viewer"].as_str().unwrap_or_default().to_string();
                            st.viewers.insert((id, viewer.clone()));
                            format!("{{\"status\":\"ok\",\"data\":{{\"viewer\":\"{viewer}\"}}}}")
                        }
                        "viewer_close" => {
                            let id = parsed["id"].as_str().unwrap_or_default().to_string();
                            let viewer = parsed["viewer"].as_str().unwrap_or_default().to_string();
                            if st.viewers.remove(&(id.clone(), viewer.clone())) {
                                format!(
                                    "{{\"status\":\"ok\",\"data\":{{\"viewer\":\"{viewer}\"}}}}"
                                )
                            } else {
                                "{\"status\":\"err\",\"code\":\"no-viewer\",\"message\":\"synthetic no-viewer\"}".to_string()
                            }
                        }
                        "paste" => {
                            let id = parsed["id"].as_str().unwrap_or_default().to_string();
                            let viewer = parsed["viewer"].as_str().unwrap_or_default().to_string();
                            if !st.viewers.contains(&(id.clone(), viewer.clone())) {
                                "{\"status\":\"err\",\"code\":\"no-viewer\",\"message\":\"synthetic no-viewer\"}".to_string()
                            } else {
                                let text = parsed["text"].as_str().unwrap_or_default();
                                let paste_only = text.starts_with('/') || text.starts_with('@');
                                if paste_only {
                                    st.paste_only.insert(id);
                                }
                                format!(
                                    "{{\"status\":\"ok\",\"data\":{{\"paste_only\":{paste_only},\"bracketed\":true}}}}"
                                )
                            }
                        }
                        "keys" => {
                            let id = parsed["id"].as_str().unwrap_or_default().to_string();
                            let viewer = parsed["viewer"].as_str().unwrap_or_default().to_string();
                            if !st.viewers.contains(&(id.clone(), viewer.clone())) {
                                "{\"status\":\"err\",\"code\":\"no-viewer\",\"message\":\"synthetic no-viewer\"}".to_string()
                            } else {
                                st.paste_only.remove(&id);
                                "{\"status\":\"ok\",\"data\":{}}".to_string()
                            }
                        }
                        "enter" => {
                            let id = parsed["id"].as_str().unwrap_or_default().to_string();
                            let viewer = parsed["viewer"].as_str().unwrap_or_default().to_string();
                            if !st.viewers.contains(&(id.clone(), viewer.clone())) {
                                "{\"status\":\"err\",\"code\":\"no-viewer\",\"message\":\"synthetic no-viewer\"}".to_string()
                            } else if parsed["from_composer"].as_bool().unwrap_or(false)
                                && st.paste_only.contains(&id)
                            {
                                "{\"status\":\"err\",\"code\":\"paste-only\",\"message\":\"synthetic paste-only\"}".to_string()
                            } else {
                                st.paste_only.remove(&id);
                                "{\"status\":\"ok\",\"data\":{}}".to_string()
                            }
                        }
                        "kill" => {
                            "{\"status\":\"ok\",\"data\":{\"exit_code\":null,\"forced\":false}}"
                                .to_string()
                        }
                        _ => "{\"status\":\"ok\",\"data\":{}}".to_string(),
                    }
                };
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    FakeRunner {
        conns,
        reqs,
        socket: sock,
    }
}

async fn post_json(addr: std::net::SocketAddr, suffix: &str, body: &str) -> reqwest::Response {
    client()
        .post(format!("{}/api/terms{}", base_url(addr), suffix))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn input_opens_the_spa_viewer_lazily_and_composer_enter_is_refused_after_paste_only() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_stateful(tmp.path());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    // No viewer was ever opened: the first input call must still work
    // because the relay opens the `spa` viewer idempotently first.
    let resp = post_json(addr, &format!("/{TERM_ID}/keys"), "{\"keys\":[\"C-c\"]}").await;
    assert_eq!(resp.status().as_u16(), 200);
    // A composer paste (text starting with `/`) sets paste_only; the
    // next composer Enter must be refused (409) with nothing written.
    let resp = post_json(
        addr,
        &format!("/{TERM_ID}/paste"),
        "{\"text\":\"/refresh\"}",
    )
    .await;
    assert_eq!(resp.status().as_u16(), 200);
    let resp = post_json(addr, &format!("/{TERM_ID}/enter"), "{}").await;
    assert_eq!(resp.status().as_u16(), 409);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-conflict");
    // The enter carried `from_composer: true` and the `spa` viewer.
    let reqs = fake.reqs.lock().unwrap();
    let ops: Vec<&str> = reqs.iter().map(|r| r["op"].as_str().unwrap()).collect();
    assert!(
        ops.first() == Some(&"viewer_open"),
        "first op must be the lazy viewer_open, got {ops:?}"
    );
    let enter = reqs.iter().find(|r| r["op"] == "enter").unwrap();
    assert_eq!(enter["from_composer"], true);
    assert_eq!(enter["viewer"], "spa");
    assert_eq!(enter["id"], TERM_ID);
    let paste = reqs.iter().find(|r| r["op"] == "paste").unwrap();
    assert_eq!(paste["viewer"], "spa");
    assert_eq!(paste["text"], "/refresh");
}

#[tokio::test]
async fn paste_with_enter_is_one_request_that_pastes_then_enters() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_stateful(tmp.path());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    // `enter: true`: ONE HTTP request, the runner sees paste then enter.
    let resp = post_json(
        addr,
        &format!("/{TERM_ID}/paste"),
        "{\"text\":\"hello\",\"enter\":true}",
    )
    .await;
    let (status, text) = body_text(resp).await;
    assert_eq!(status, 200, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["entered"], true, "{text}");
    assert_eq!(v["paste_only"], false);
    assert_eq!(v["bracketed"], true);
    assert!(v.get("enter_error").is_none(), "{text}");
    {
        let reqs = fake.reqs.lock().unwrap();
        let ops: Vec<&str> = reqs
            .iter()
            .map(|r| r["op"].as_str().unwrap())
            .filter(|o| *o == "paste" || *o == "enter")
            .collect();
        assert_eq!(ops, ["paste", "enter"]);
        let enter = reqs.iter().find(|r| r["op"] == "enter").unwrap();
        assert_eq!(enter["from_composer"], true);
        assert_eq!(enter["viewer"], "spa");
    }
    // Without the option the answer carries no `entered` and no enter is sent.
    let before = fake.reqs.lock().unwrap().len();
    let resp = post_json(addr, &format!("/{TERM_ID}/paste"), "{\"text\":\"plain\"}").await;
    let (status, text) = body_text(resp).await;
    assert_eq!(status, 200, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(v.get("entered").is_none(), "{text}");
    let reqs = fake.reqs.lock().unwrap();
    assert!(
        reqs[before..].iter().all(|r| r["op"] != "enter"),
        "a plain paste must not press Enter"
    );
}

#[tokio::test]
async fn paste_with_enter_keeps_pasted_not_sent_distinct_from_a_failed_paste() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_stateful(tmp.path());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    // The paste lands (a leading `/` is paste_only), the Enter is refused:
    // 200 with `entered: false` and the refusal, never an error status.
    let resp = post_json(
        addr,
        &format!("/{TERM_ID}/paste"),
        "{\"text\":\"/refresh\",\"enter\":true}",
    )
    .await;
    let (status, text) = body_text(resp).await;
    assert_eq!(status, 200, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["paste_only"], true);
    assert_eq!(v["entered"], false, "{text}");
    assert_eq!(v["enter_error"]["status"], 409, "{text}");
    assert!(
        v["enter_error"]["type"]
            .as_str()
            .unwrap()
            .ends_with("terminal-conflict"),
        "{text}"
    );
    assert!(v["enter_error"]["detail"].as_str().is_some());
}

/// The list says which browser took the size, never one that did not name
/// itself, and nobody once the size was given back or is another owner's.
#[tokio::test]
async fn the_list_names_the_browser_that_took_the_size() {
    let row = |owner: &str| {
        ok_reply(
            &serde_json::json!([{
                "id": TERM_ID, "harness": "omp", "cwd": "/work/proj", "pane_pid": 1,
                "cols": 80, "rows": 24, "pane_dead": false, "grid_owner": owner,
                "grid_browser": {"id": "from-the-runner", "here": true},
            }])
            .to_string(),
        )
    };
    let c = client();
    for (owner, named) in [("kb-term", true), ("local:7", false)] {
        let mut replies = std::collections::HashMap::new();
        replies.insert("list".to_string(), row(owner));
        replies.insert(
            "take_size".to_string(),
            ok_reply("{\"cols\":80,\"rows\":24,\"owner\":\"kb-term\"}"),
        );
        replies.insert("release_size".to_string(), ok_reply("{}"));
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), replies);
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let post = |op: &str, body: &'static str, browser: Option<&'static str>| {
            let mut req = c
                .post(format!("{}/api/terms/{TERM_ID}/{op}", base_url(addr)))
                .header("Origin", origin_header(addr))
                .header("x-kb-intent", "terminal")
                .header("Content-Type", "application/json")
                .body(body);
            if let Some(b) = browser {
                req = req.header("x-kb-browser", b);
            }
            req.send()
        };
        let holder = || async {
            let resp = c
                .get(format!("{}/api/terms", base_url(addr)))
                .header("Origin", origin_header(addr))
                .header("x-kb-intent", "terminal")
                .send()
                .await
                .unwrap();
            let v: serde_json::Value = resp.json().await.unwrap();
            v["terms"][0]["grid_browser"].clone()
        };
        const SIZE: &str = "{\"cols\":80,\"rows\":24}";
        assert!(holder().await.is_null(), "nobody took it yet");

        let resp = post("take-size", SIZE, Some("phone000phone000"))
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let want = serde_json::json!({"id": "phone000phone000", "here": false});
        let got = holder().await;
        assert_eq!(
            got,
            if named { want } else { serde_json::Value::Null },
            "{owner}"
        );

        for (op, body, browser) in [
            ("take-size", SIZE, None),
            ("take-size", SIZE, Some("Not A Token")),
            ("release-size", "{}", Some("phone000phone000")),
        ] {
            post("take-size", SIZE, Some("desk0000desk0000"))
                .await
                .unwrap();
            assert_eq!(
                post(op, body, browser).await.unwrap().status().as_u16(),
                200
            );
            assert!(holder().await.is_null(), "{op} {browser:?}");
        }
    }
}

#[tokio::test]
async fn relay_payloads_carry_the_requested_fields() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    replies.insert("launch".to_string(), ok_reply("{\"id\":\"abcd1234\"}"));
    replies.insert(
        "take_size".to_string(),
        ok_reply("{\"cols\":80,\"rows\":24,\"owner\":\"kb-term\"}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    // Launch without cols/rows: the relay must send nulls so the
    // runner's own 120x40 default applies.
    let resp = post_json(addr, "", "{\"harness\":\"omp\",\"cwd\":\"/work/proj\"}").await;
    assert_eq!(resp.status().as_u16(), 201);
    // Launch with cols/rows passes them through.
    let resp = post_json(
        addr,
        "",
        "{\"harness\":\"omp\",\"cwd\":\"/work/proj\",\"cols\":100,\"rows\":30}",
    )
    .await;
    assert_eq!(resp.status().as_u16(), 201);
    // take-size must NOT force: a foreign grid owner must surface
    // `grid-owned` instead of being stomped.
    let resp = post_json(
        addr,
        &format!("/{TERM_ID}/take-size"),
        "{\"cols\":80,\"rows\":24}",
    )
    .await;
    assert_eq!(resp.status().as_u16(), 200);
    let reqs = fake.reqs.lock().unwrap();
    let launches: Vec<&serde_json::Value> = reqs.iter().filter(|r| r["op"] == "launch").collect();
    assert_eq!(launches.len(), 2);
    assert!(
        launches[0]["cols"].is_null(),
        "omitted cols must be null: {}",
        launches[0]
    );
    assert!(
        launches[0]["rows"].is_null(),
        "omitted rows must be null: {}",
        launches[0]
    );
    assert_eq!(launches[1]["cols"], 100);
    assert_eq!(launches[1]["rows"], 30);
    let take = reqs.iter().find(|r| r["op"] == "take_size").unwrap();
    assert_eq!(take["force"], false, "take-size must send force:false");
    assert_eq!(take["owner"], "kb-term");
    assert_eq!(take["id"], TERM_ID);
    assert_eq!(take["cols"], 80);
    assert_eq!(take["rows"], 24);
}

#[tokio::test]
async fn every_relay_carries_the_exact_runner_request() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[TERM_ID]));
    replies.insert("launch".to_string(), ok_reply("{\"id\":\"abcd1234\"}"));
    replies.insert("viewer_open".to_string(), ok_reply("{\"viewer\":\"spa\"}"));
    replies.insert("viewer_close".to_string(), ok_reply("{\"viewer\":\"spa\"}"));
    replies.insert(
        "paste".to_string(),
        ok_reply("{\"paste_only\":false,\"bracketed\":true}"),
    );
    replies.insert("enter".to_string(), ok_reply("{}"));
    replies.insert("keys".to_string(), ok_reply("{}"));
    replies.insert(
        "kill".to_string(),
        ok_reply("{\"exit_code\":null,\"forced\":false}"),
    );
    replies.insert(
        "take_size".to_string(),
        ok_reply("{\"cols\":80,\"rows\":24,\"owner\":\"kb-term\"}"),
    );
    replies.insert("read".to_string(), ok_reply("{\"text\":\"\"}"));
    replies.insert("history".to_string(), ok_reply("{\"text\":\"\"}"));
    replies.insert(
        "grid".to_string(),
        ok_reply("{\"cols\":120,\"rows\":40,\"owner\":null}"),
    );
    replies.insert("release_size".to_string(), ok_reply("{}"));
    replies.insert("resize".to_string(), ok_reply("{}"));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;

    // Drive one route, return exactly the runner requests it produced.
    async fn drive(
        fake: &FakeRunner,
        addr: std::net::SocketAddr,
        method: &str,
        suffix: &str,
        body: &str,
    ) -> Vec<serde_json::Value> {
        let before = fake.reqs.lock().unwrap().len();
        let url = format!("{}/api/terms{suffix}", base_url(addr));
        let req = if method == "GET" {
            client().get(url)
        } else {
            client()
                .post(url)
                .header("Content-Type", "application/json")
                .body(body.to_string())
        };
        let resp = req
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        assert!(
            (200..300).contains(&status),
            "{method} {suffix} must succeed, got {status}"
        );
        // Without the pings: the daemon asks one by itself once it saw a list.
        let mut asked = fake.reqs.lock().unwrap()[before..].to_vec();
        asked.retain(|r| r["op"] != "ping");
        asked
    }
    let id = TERM_ID;
    let open = serde_json::json!({"op": "viewer_open", "id": id, "viewer": "spa"});

    assert_eq!(
        drive(&fake, addr, "GET", "", "").await,
        vec![serde_json::json!({"op": "list"})]
    );
    assert_eq!(
        drive(
            &fake,
            addr,
            "POST",
            "",
            "{\"harness\":\"omp\",\"cwd\":\"/work/proj\"}"
        )
        .await,
        vec![
            // HUBGUARD: the cap pre-check precedes the launch.
            serde_json::json!({"op": "list"}),
            serde_json::json!({
                "op": "launch", "harness": "omp", "argv": null, "resume_sid": null,
                "cwd": "/work/proj", "cols": null, "rows": null, "env": null,
                "exit_keys": null,
            }),
        ]
    );
    assert_eq!(
        drive(&fake, addr, "POST", &format!("/{id}/ticket"), "{}").await,
        vec![serde_json::json!({"op": "exists", "id": id})]
    );
    assert_eq!(
        drive(
            &fake,
            addr,
            "POST",
            &format!("/{id}/paste"),
            "{\"text\":\"hello\"}"
        )
        .await,
        vec![
            open.clone(),
            serde_json::json!({"op": "paste", "id": id, "viewer": "spa", "text": "hello"}),
        ]
    );
    assert_eq!(
        drive(&fake, addr, "POST", &format!("/{id}/enter"), "{}").await,
        vec![
            open.clone(),
            serde_json::json!({
                "op": "enter", "id": id, "viewer": "spa",
                "blocked": false, "from_composer": true,
            }),
        ]
    );
    assert_eq!(
        drive(
            &fake,
            addr,
            "POST",
            &format!("/{id}/keys"),
            "{\"keys\":[\"C-c\",\"Enter\"]}"
        )
        .await,
        vec![
            open.clone(),
            serde_json::json!({
                "op": "keys", "id": id, "viewer": "spa",
                "input": {"kind": "named", "named": ["C-c", "Enter"]},
            }),
        ]
    );
    assert_eq!(
        drive(
            &fake,
            addr,
            "POST",
            &format!("/{id}/take-size"),
            "{\"cols\":80,\"rows\":24}"
        )
        .await,
        vec![serde_json::json!({
            "op": "take_size", "id": id, "cols": 80, "rows": 24,
            "owner": "kb-term", "force": false,
        })]
    );
    assert_eq!(
        drive(&fake, addr, "GET", &format!("/{id}/read"), "").await,
        vec![serde_json::json!({"op": "read", "id": id})]
    );
    assert_eq!(
        drive(&fake, addr, "GET", &format!("/{id}/history"), "").await,
        vec![serde_json::json!({"op": "history", "id": id})]
    );
    assert_eq!(
        drive(&fake, addr, "GET", &format!("/{id}/grid"), "").await,
        vec![serde_json::json!({"op": "grid", "id": id})]
    );
    assert_eq!(
        drive(&fake, addr, "POST", &format!("/{id}/release-size"), "{}").await,
        vec![serde_json::json!({"op": "release_size", "id": id, "owner": "kb-term"})]
    );
    assert_eq!(
        drive(
            &fake,
            addr,
            "POST",
            &format!("/{id}/resize"),
            "{\"cols\":100,\"rows\":30}"
        )
        .await,
        vec![serde_json::json!({"op": "resize", "id": id, "cols": 100, "rows": 30})]
    );
    assert_eq!(
        drive(&fake, addr, "POST", &format!("/{id}/viewer-close"), "{}").await,
        vec![serde_json::json!({"op": "viewer_close", "id": id, "viewer": "spa"})]
    );
    assert_eq!(
        drive(&fake, addr, "POST", &format!("/{id}/kill"), "{}").await,
        vec![
            serde_json::json!({"op": "kill", "id": id, "grace_secs": null}),
            serde_json::json!({"op": "viewer_close", "id": id, "viewer": "spa"}),
        ]
    );
}

#[tokio::test]
async fn paste_text_boundary_is_exactly_32kib() {
    let mut replies = std::collections::HashMap::new();
    replies.insert("viewer_open".to_string(), ok_reply("{\"viewer\":\"spa\"}"));
    replies.insert(
        "paste".to_string(),
        ok_reply("{\"paste_only\":false,\"bracketed\":true}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    async fn paste(addr: std::net::SocketAddr, text: String) -> u16 {
        let body = format!("{{\"text\":\"{text}\"}}");
        post_json(addr, &format!("/{TERM_ID}/paste"), &body)
            .await
            .status()
            .as_u16()
    }
    assert_eq!(
        paste(addr, "a".repeat(32 * 1024)).await,
        200,
        "exactly 32 KiB passes"
    );
    assert_eq!(
        paste(addr, "a".repeat(32 * 1024 + 1)).await,
        413,
        "32 KiB + 1 fails"
    );
    // `é` is 2 bytes: 16384 of them are exactly 32 KiB of bytes.
    assert_eq!(
        paste(addr, "é".repeat(16384)).await,
        200,
        "multibyte exact boundary"
    );
    assert_eq!(
        paste(addr, "é".repeat(16385)).await,
        413,
        "multibyte one over"
    );
}

#[tokio::test]
async fn grid_release_resize_and_viewer_close_relay_to_the_runner() {
    let mut replies = std::collections::HashMap::new();
    replies.insert(
        "grid".to_string(),
        ok_reply("{\"cols\":120,\"rows\":40,\"owner\":null}"),
    );
    replies.insert("release_size".to_string(), ok_reply("{}"));
    replies.insert("resize".to_string(), ok_reply("{}"));
    replies.insert("viewer_close".to_string(), ok_reply("{\"viewer\":\"spa\"}"));
    replies.insert("viewer_open".to_string(), ok_reply("{\"viewer\":\"spa\"}"));
    replies.insert(
        "kill".to_string(),
        ok_reply("{\"exit_code\":null,\"forced\":false}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    // GET /grid.
    let resp = client()
        .get(format!("{}/api/terms/{TERM_ID}/grid", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    // POST /release-size, /resize, /viewer-close.
    for (path, body) in [
        (format!("/{TERM_ID}/release-size"), "{}"),
        (format!("/{TERM_ID}/resize"), "{\"cols\":80,\"rows\":24}"),
        (format!("/{TERM_ID}/viewer-close"), "{}"),
    ] {
        let resp = post_json(addr, &path, body).await;
        assert_eq!(resp.status().as_u16(), 200, "path {path}");
    }
    // A successful kill also closes the `spa` viewer best-effort.
    let resp = post_json(addr, &format!("/{TERM_ID}/kill"), "{}").await;
    assert_eq!(resp.status().as_u16(), 200);
    let reqs = fake.reqs.lock().unwrap();
    let ops: Vec<&str> = reqs.iter().map(|r| r["op"].as_str().unwrap()).collect();
    for op in ["grid", "release_size", "resize", "viewer_close"] {
        assert!(ops.contains(&op), "op {op} must relay, got {ops:?}");
    }
    let release = reqs.iter().find(|r| r["op"] == "release_size").unwrap();
    assert_eq!(release["owner"], "kb-term");
    let resize = reqs.iter().find(|r| r["op"] == "resize").unwrap();
    assert_eq!(resize["cols"], 80);
    assert_eq!(resize["rows"], 24);
    let close = reqs.iter().find(|r| r["op"] == "viewer_close").unwrap();
    assert_eq!(close["viewer"], "spa");
    // kill closes the viewer after success.
    let kill_pos = ops.iter().position(|o| *o == "kill").unwrap();
    assert!(
        ops[kill_pos + 1..].contains(&"viewer_close"),
        "kill must close the spa viewer afterwards, got {ops:?}"
    );
}

/// R6: an id inside the kb-side grammar (`^[a-z0-9]{1,32}$`, the single
/// validator in `terminal/binding.rs`) that the runner rejects
/// (`invalid-id`) or does not know (`not-found`) is relayed as the mapped
/// 400/404, never a 502, and the gate does reach the runner for it (no
/// kb-side 8..=12 narrowing).
#[tokio::test]
async fn kb_grammar_ids_the_runner_rejects_or_does_not_know_map_to_4xx_never_502() {
    for id in ["a", "ab12", "a".repeat(32).as_str()] {
        for (code, want) in [("invalid-id", 400u16), ("not-found", 404)] {
            let mut replies = std::collections::HashMap::new();
            replies.insert(
                "kill".to_string(),
                format!(
                    "{{\"status\":\"err\",\"code\":\"{code}\",\"message\":\"synthetic {code}\"}}"
                ),
            );
            let tmp = tempfile::tempdir().unwrap();
            let fake = spawn_fake(tmp.path(), replies);
            let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
            let resp = client()
                .post(format!("{}/api/terms/{id}/kill", base_url(addr)))
                .header("Origin", origin_header(addr))
                .header("x-kb-intent", "terminal")
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status().as_u16(), want, "id {id} code {code}");
            assert_eq!(
                fake.conns.load(Ordering::SeqCst),
                1,
                "id {id} must reach the runner, not be refused kb-side"
            );
        }
    }
}

/// BPH-A4: `POST …/kill?only=stale` is a reap-only request. The runner is
/// sent `reap` (never `kill`, never a viewer close); success is a 200, a
/// holder that answers is the typed 409 `terminal-not-stale`, and a runner
/// that predates the op is the typed 409 `terminal-reap-unsupported` with NO
/// fall back to a kill.
#[tokio::test]
async fn reap_only_kill_sends_reap_and_never_a_kill() {
    async fn run(reply: Option<&str>) -> (u16, String, Vec<String>) {
        let mut replies = std::collections::HashMap::new();
        if let Some(r) = reply {
            replies.insert("reap".to_string(), r.to_string());
        }
        // A kill must never be asked for; if it were, this would say ok.
        replies.insert(
            "kill".to_string(),
            ok_reply("{\"exit_code\":null,\"forced\":false}"),
        );
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), replies);
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let resp = client()
            .post(format!(
                "{}/api/terms/{TERM_ID}/kill?only=stale",
                base_url(addr)
            ))
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        let (status, text) = body_text(resp).await;
        let ops = fake
            .reqs
            .lock()
            .unwrap()
            .iter()
            .map(|r| r["op"].as_str().unwrap().to_string())
            .collect();
        (status, text, ops)
    }

    let (status, _text, ops) = run(Some(&ok_reply("{\"stale_removed\":true}"))).await;
    assert_eq!(status, 200);
    assert_eq!(ops, vec!["reap".to_string()], "only the reap op, no kill");

    let (status, text, ops) = run(Some(
        "{\"status\":\"err\",\"code\":\"not-stale\",\"message\":\"the holder of abcd1234 answers; nothing was removed\"}",
    ))
    .await;
    assert_eq!(status, 409);
    assert_problem(&text, "urn:kb:errors:terminal-not-stale");
    assert!(
        text.contains("answers"),
        "the runner's words reach the SPA: {text}"
    );
    assert_eq!(ops, vec!["reap".to_string()]);

    // An old runner: the op is an unknown variant. Refused, never a kill.
    let (status, text, ops) = run(Some(
        "{\"status\":\"err\",\"code\":\"bad-request\",\"message\":\"bad request: unknown variant `reap`, expected one of `list`, `launch`\"}",
    ))
    .await;
    assert_eq!(status, 409);
    assert_problem(&text, "urn:kb:errors:terminal-reap-unsupported");
    assert_eq!(ops, vec!["reap".to_string()], "no fall back to kill");
}

/// BPH-A4: any `only` value but `stale` is a 400 that never reaches the
/// runner, and a plain kill (no query) still sends `kill`.
#[tokio::test]
async fn kill_only_param_is_closed_and_the_plain_kill_is_unchanged() {
    let mut replies = std::collections::HashMap::new();
    replies.insert(
        "kill".to_string(),
        ok_reply("{\"exit_code\":null,\"forced\":false}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let resp = client()
        .post(format!(
            "{}/api/terms/{TERM_ID}/kill?only=all",
            base_url(addr)
        ))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
    let resp = post_json(addr, &format!("/{TERM_ID}/kill"), "{}").await;
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(fake.reqs.lock().unwrap()[0]["op"], "kill");
}

/// `tracing-subscriber` writer that retains every line the server logs.
#[derive(Clone)]
struct CaptureWriter {
    buf: Arc<Mutex<Vec<u8>>>,
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureWriter {
    type Writer = CaptureWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl std::io::Write for CaptureWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.buf.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn ticket_and_paste_text_never_reach_the_tracing_output() {
    let capture = CaptureWriter {
        buf: Arc::new(Mutex::new(Vec::new())),
    };
    tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .try_init()
        .expect("the capture subscriber must install in the test process");
    tracing::info!("capture-test-marker");

    let mut replies = std::collections::HashMap::new();
    replies.insert("list".to_string(), list_reply(&[TERM_ID]));
    replies.insert("viewer_open".to_string(), ok_reply("{\"viewer\":\"spa\"}"));
    replies.insert("paste".to_string(), ok_reply("{\"pasted\":true}"));
    replies.insert("term_sessions".to_string(), tell_attests());
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    const SENTINEL: &str = "synthetic-paste-sentinel-9f2c";
    const TOLD: &str = "synthetic-told-sentinel-c07d";

    // Mint a ticket and take it back out of the response body (the only
    // place it is allowed to be).
    let resp = c
        .post(format!("{}/api/terms/{TERM_ID}/ticket", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let (_s, mint_text) = body_text(resp).await;
    let ticket = serde_json::from_str::<serde_json::Value>(&mint_text).unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_string();

    // Paste uniquely identifiable text through the relay.
    let resp = c
        .post(format!("{}/api/terms/{TERM_ID}/paste", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body(format!("{{\"text\":\"{}\"}}", SENTINEL))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);

    // A line for the operator, sent and refused.
    for (text, status) in [
        (TOLD.to_string(), 200),
        (format!("{TOLD}\n{TOLD}"), 400),
        (format!("{TOLD} ghp_{}", "a1B2".repeat(9)), 422),
    ] {
        let resp = tell_post(&c, addr, TERM_ID, &text).send().await.unwrap();
        let (got, answer) = body_text(resp).await;
        assert_eq!(got, status, "{answer}");
        assert!(!answer.contains(TOLD), "{answer}");
    }

    // Everything the server (and this test process) logged while
    // serving the requests above.
    let logged = String::from_utf8_lossy(&capture.buf.lock().unwrap()).into_owned();
    assert!(
        logged.contains("capture-test-marker"),
        "the capture must retain log lines; got: {logged}"
    );
    assert!(
        !logged.contains(&ticket),
        "the ticket must never reach the log stream"
    );
    assert!(
        !logged.contains(SENTINEL),
        "paste text must never reach the log stream"
    );
    assert!(
        !logged.contains(TOLD),
        "what an agent told must never reach the log stream"
    );
}

/// Every GET route the gate covers, media included (FUMINSERVER: the
/// media route was missing from the Rust table).
fn every_get_suffix() -> Vec<String> {
    let mut v: Vec<String> = ["", "/abcd1234/read", "/abcd1234/history", "/abcd1234/grid"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    v.push(format!("/media/{}", "a".repeat(64)));
    // FXLS: the working-area listing and download routes take the same
    // `gate_read` gate, so every refusal row below covers them and asserts
    // the runner is never dialled.
    v.push("/abcd1234/ls".to_string());
    v.push("/abcd1234/file".to_string());
    v.push("/abcd1234/ls?path=sub&root=up".to_string());
    v.push("/abcd1234/file?path=a.txt".to_string());
    // FILERECENT: the agent-written-files walk is the same `ls` route behind
    // the same `gate_read` gate; a refused request never dials the runner.
    v.push("/abcd1234/ls?recent=1".to_string());
    // The list of changed files and one file's diff: the same gate.
    v.push("/abcd1234/changes?base=branch".to_string());
    v.push("/abcd1234/changes?copy=0123456789abcdef".to_string());
    v.push("/abcd1234/copies".to_string());
    v.push("/abcd1234/diff?path=a.txt&base=head".to_string());
    // AGENTS: the list of the session's agents and the turns of one of them.
    v.push("/abcd1234/agents".to_string());
    v.push("/abcd1234/agents?run=wf_1".to_string());
    v.push("/abcd1234/agents/a1/tail?run=wf_1".to_string());
    // AGENTDATA: what one of them was asked, did and gave back.
    v.push("/abcd1234/agents/a1/about?run=wf_1&rev=1-2-3".to_string());
    v.push("/abcd1234/agents/a1/asked?run=wf_1".to_string());
    v.push("/abcd1234/agents/a1/steps?run=wf_1&kind=check".to_string());
    // BROWSEROOT: a `browse:<n>` root is behind the same gate, and a refused
    // request never dials the runner whatever the root names.
    v.push("/abcd1234/ls?root=browse:0&path=sub".to_string());
    v.push("/abcd1234/file?root=browse:0&path=a.txt".to_string());
    v.push("/abcd1234/file?root=browse:9&path=a.txt".to_string());
    // FXSAVE: the kept-original read takes the same `gate_read` gate.
    v.push("/abcd1234/kept/0123456789abcdef".to_string());
    // FXKEPT: the kept-file list is a static route with the same gate.
    v.push("/files/kept".to_string());
    v.push("/files/kept?limit=5".to_string());
    // The queue of heavy jobs: static too, the same gate.
    v.push("/turns".to_string());
    // Whether a session outside kb can be moved here.
    v.push("/move/s1".to_string());
    // Whether an input box holds text: static, the same gate.
    v.push("/typed?ids=abcd1234".to_string());
    // What the last restart of the machine closed, and one of them in full.
    v.push("/restart".to_string());
    v.push("/restart/abcd1234".to_string());
    v
}

/// A disabled tier answers a bodiless 404 on every GET (media included)
/// even when the request carries NO intent header and no Origin: the
/// enabled check runs before the intent check, so a disabled daemon
/// never answers 403 (which would name the feature).
#[tokio::test]
async fn disabled_tier_get_without_intent_is_a_bodiless_404_not_403() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(TerminalSection::default(), &fake, false).await;
    let c = client();
    for suffix in every_get_suffix() {
        for with_origin in [false, true] {
            let mut req = c.get(format!("{}/api/terms{suffix}", base_url(addr)));
            if with_origin {
                req = req.header("Origin", origin_header(addr));
            }
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 404, "{suffix} origin={with_origin}");
            assert!(resp.headers().get("content-type").is_none(), "{suffix}");
            let (_s, text) = body_text(resp).await;
            assert!(text.is_empty(), "{suffix} must be bodiless, got: {text}");
        }
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

/// The refusal rows the table was missing, over every GET route including
/// the media route: an own-Origin request that carries a cross-site
/// `Sec-Fetch-Site` is refused (the Origin alone must not admit it), and
/// the media route refuses a missing intent, a foreign Origin and a token
/// caller like the other GETs. No refused GET dials the runner.
#[tokio::test]
async fn get_refusals_over_every_route_including_media_and_own_origin_cross_site() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let c = client();
    let own = origin_header(addr);
    for suffix in every_get_suffix() {
        let get = || c.get(format!("{}/api/terms{suffix}", base_url(addr)));
        for site in ["cross-site", "same-site"] {
            let resp = get()
                .header("x-kb-intent", "terminal")
                .header("Origin", own.clone())
                .header("sec-fetch-site", site)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status().as_u16(), 403, "{suffix} own origin {site}");
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "terminal-origin-refused");
        }
        let resp = get().header("Origin", own.clone()).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{suffix} no intent");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-intent-required");
        let resp = get()
            .header("x-kb-intent", "terminal")
            .header("Origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{suffix} foreign origin");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-origin-refused");
        let resp = get()
            .header("x-kb-intent", "terminal")
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{suffix} token caller");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-token-refused");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

/// The Sec-Fetch-Site refusal names its own cause: same problem URN and
/// 403, but a detail distinct from the Origin refusal's, on every GET.
#[tokio::test]
async fn sec_fetch_site_refusal_has_its_own_detail() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let detail_of = |text: &str| -> String {
        serde_json::from_str::<serde_json::Value>(text)
            .unwrap()
            .get("detail")
            .and_then(|d| d.as_str())
            .unwrap_or_default()
            .to_string()
    };
    for suffix in every_get_suffix() {
        let url = format!("{}/api/terms{suffix}", base_url(addr));
        let resp = c
            .get(&url)
            .header("x-kb-intent", "terminal")
            .header("sec-fetch-site", "cross-site")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{suffix}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-origin-refused");
        let site_detail = detail_of(&text);
        assert!(
            site_detail.contains("Sec-Fetch-Site"),
            "{suffix}: the detail must name the header, got: {site_detail}"
        );
        let resp = c
            .get(&url)
            .header("x-kb-intent", "terminal")
            .header("Origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        let (_s, text) = body_text(resp).await;
        let origin_detail = detail_of(&text);
        assert!(!origin_detail.contains("Sec-Fetch-Site"), "{origin_detail}");
        assert_ne!(site_detail, origin_detail, "{suffix}");
    }
}

/// Restores `KB_DEV_ORIGIN_ANY` on drop, even when an assert panics.
struct DevOriginAny(Option<std::ffi::OsString>);

impl Drop for DevOriginAny {
    fn drop(&mut self) {
        match self.0.take() {
            Some(v) => std::env::set_var("KB_DEV_ORIGIN_ANY", v),
            None => std::env::remove_var("KB_DEV_ORIGIN_ANY"),
        }
    }
}

/// `KB_DEV_ORIGIN_ANY=1` widens the daemon's CORS-style `origin_allowed`
/// for any localhost origin; it must NOT widen the terminal GET gate: a
/// foreign-port localhost Origin is still refused on every GET route.
#[tokio::test]
async fn kb_dev_origin_any_does_not_open_a_terminal_get() {
    let _restore = DevOriginAny(std::env::var_os("KB_DEV_ORIGIN_ANY"));
    std::env::set_var("KB_DEV_ORIGIN_ANY", "1");
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    for suffix in every_get_suffix() {
        let resp = c
            .get(format!("{}/api/terms{suffix}", base_url(addr)))
            .header("x-kb-intent", "terminal")
            .header("Origin", "http://localhost:9999")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{suffix}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-origin-refused");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

// ---------------------------------------------------------------------------
// kbt2 PQSTORE — `/api/term-prompts/{project}[/{item}]`, the daemon-owned
// per-project prompt queue. Same gate as every terminal route; the fake
// runner is only here so `boot` has a socket, and no prompt route may ever
// dial it.
// ---------------------------------------------------------------------------

const PQ_SENTINEL: &str = "synthetic-queue-sentinel-5d1e";
const PQ_ITEM: &str = "q_0123456789ab";

fn pq_url(addr: std::net::SocketAddr, suffix: &str) -> String {
    format!("{}/api/term-prompts{suffix}", base_url(addr))
}

/// A browser-shaped mutation: own Origin + intent + JSON.
fn pq_req(
    c: &reqwest::Client,
    method: reqwest::Method,
    addr: std::net::SocketAddr,
    suffix: &str,
) -> reqwest::RequestBuilder {
    c.request(method, pq_url(addr, suffix))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
}

/// A browser-shaped same-origin GET: intent only, no Origin.
fn pq_get(
    c: &reqwest::Client,
    addr: std::net::SocketAddr,
    suffix: &str,
) -> reqwest::RequestBuilder {
    c.get(pq_url(addr, suffix))
        .header("x-kb-intent", "terminal")
}

async fn pq_add(
    c: &reqwest::Client,
    addr: std::net::SocketAddr,
    project: &str,
    text: &str,
) -> serde_json::Value {
    let resp = pq_req(c, reqwest::Method::POST, addr, &format!("/{project}"))
        .body(serde_json::json!({ "text": text }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 201);
    resp.json().await.unwrap()
}

fn find_file(root: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    for ent in std::fs::read_dir(root).ok()?.flatten() {
        let p = ent.path();
        if p.is_dir() {
            if let Some(f) = find_file(&p, name) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    None
}

fn pq_ledger(tmp: &tempfile::TempDir, project: &str) -> std::path::PathBuf {
    find_file(tmp.path(), &format!("{project}.json")).expect("ledger file")
}

/// The routes as `(method, suffix, body)`; PATCH/DELETE carry a valid
/// `If-Match` in the gate tests so a refusal can only come from the gate.
fn pq_routes() -> Vec<(reqwest::Method, String, Option<&'static str>)> {
    let send = format!("/demo/{PQ_ITEM}/send");
    vec![
        (reqwest::Method::GET, String::new(), None),
        (reqwest::Method::POST, send, None),
        (reqwest::Method::GET, "/demo".to_string(), None),
        (
            reqwest::Method::POST,
            "/demo".to_string(),
            Some("{\"text\":\"hi\"}"),
        ),
        (
            reqwest::Method::PATCH,
            format!("/demo/{PQ_ITEM}"),
            Some("{\"done\":true}"),
        ),
        (reqwest::Method::DELETE, format!("/demo/{PQ_ITEM}"), None),
    ]
}

#[tokio::test]
async fn disabled_by_default_returns_bodiless_404_on_every_term_prompts_route() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(TerminalSection::default(), &fake, false).await;
    let c = client();
    for (m, suffix, body) in pq_routes() {
        let mut req = pq_req(&c, m.clone(), addr, &suffix).header("If-Match", "\"0\"");
        if let Some(b) = body {
            req = req.body(b.to_string());
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 404, "{m} {suffix}");
        assert!(resp.headers().get("content-type").is_none(), "{m} {suffix}");
        assert_eq!(
            resp.headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let (_s, text) = body_text(resp).await;
        assert!(text.is_empty(), "{m} {suffix} must be bodiless, got {text}");
    }
    // A disabled tier answers 404 even with no intent and no Origin.
    let resp = c.get(pq_url(addr, "/demo")).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
    assert!(
        find_file(_tmp.path(), "demo.json").is_none(),
        "a disabled tier writes nothing"
    );
}

#[tokio::test]
async fn every_term_prompts_route_enforces_intent_and_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    for (m, suffix, body) in pq_routes() {
        let build = |origin: Option<&str>, intent: Option<&str>| {
            let mut req = c
                .request(m.clone(), pq_url(addr, &suffix))
                .header("Content-Type", "application/json")
                .header("If-Match", "\"0\"");
            if let Some(o) = origin {
                req = req.header("Origin", o);
            }
            if let Some(i) = intent {
                req = req.header("x-kb-intent", i);
            }
            if let Some(b) = body {
                req = req.body(b.to_string());
            }
            req
        };
        let own = origin_header(addr);
        // No intent, and a wrong intent, with a good Origin.
        for intent in [None, Some("nope")] {
            let resp = build(Some(&own), intent).send().await.unwrap();
            assert_eq!(
                resp.status().as_u16(),
                403,
                "{m} {suffix} intent {intent:?}"
            );
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "terminal-intent-required");
        }
        // A present wrong Origin (an artifact subdomain, a foreign host).
        // On a mutation the daemon-wide Origin middleware may answer first
        // with its own `origin-refused`; either way it is a 403 that never
        // reaches the handler's store.
        for origin in ["http://x.artifacts.localhost", "https://evil.example"] {
            let resp = build(Some(origin), Some("terminal")).send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 403, "{m} {suffix} origin {origin}");
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "origin-refused");
        }
        // No Origin: refused on every mutation; a same-origin GET is the
        // one shape that legitimately omits it.
        let resp = build(None, Some("terminal")).send().await.unwrap();
        if m == reqwest::Method::GET {
            assert_eq!(
                resp.status().as_u16(),
                200,
                "GET without Origin is admitted"
            );
        } else {
            assert_eq!(resp.status().as_u16(), 403, "{m} {suffix} without Origin");
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "terminal-origin-refused");
        }
    }
    // A cross-site fetch is refused on the GET.
    let resp = pq_get(&c, addr, "/demo")
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
    assert!(
        find_file(tmp.path(), "demo.json").is_none(),
        "a refused request must write nothing"
    );
}

#[tokio::test]
async fn term_prompts_refuse_token_callers_and_loopback_without_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let c = client();
    for (m, suffix, body) in pq_routes() {
        // The shared (legacy) bearer token (a registry token takes the same
        // `Token` class in the gate's caller-class step):
        // the SPA-shaped request is otherwise perfect.
        let mut req = pq_req(&c, m.clone(), addr, &suffix)
            .header("If-Match", "\"0\"")
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
        if let Some(b) = body {
            req = req.body(b.to_string());
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{m} {suffix} via bearer");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-token-refused");
        // A loopback caller (this process) with neither Origin nor
        // intent: the auth bypass admits it, the gate must not.
        let mut req = c.request(m.clone(), pq_url(addr, &suffix));
        if let Some(b) = body {
            req = req
                .header("Content-Type", "application/json")
                .body(b.to_string());
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{m} {suffix} bare loopback");
    }
    assert!(find_file(tmp.path(), "demo.json").is_none());
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn term_prompts_if_match_flow_bounds_and_privacy_over_http() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();

    // A project with no file: rev 0, no items, an ETag, and nothing on disk.
    let resp = pq_get(&c, addr, "/demo").send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers().get("etag").and_then(|v| v.to_str().ok()),
        Some("\"0\"")
    );
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["rev"], 0);
    assert_eq!(v["items"].as_array().unwrap().len(), 0);
    assert!(
        find_file(tmp.path(), "demo.json").is_none(),
        "a GET must not create the ledger"
    );

    // Two adds: 201, order 0 and 1, ETag follows the rev, no-store.
    let resp = pq_req(&c, reqwest::Method::POST, addr, "/demo")
        .body(serde_json::json!({ "text": PQ_SENTINEL }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 201);
    assert_eq!(
        resp.headers().get("etag").and_then(|v| v.to_str().ok()),
        Some("\"1\"")
    );
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["items"][0]["text"], PQ_SENTINEL);
    let second = pq_add(&c, addr, "demo", "second").await;
    assert_eq!(second["rev"], 2);
    assert_eq!(second["items"][1]["order"], 1);
    let first_id = second["items"][0]["id"].as_str().unwrap().to_string();
    let item_path = format!("/demo/{first_id}");
    let ledger = pq_ledger(&tmp, "demo");

    // PATCH without If-Match: 428, nothing written.
    let before = std::fs::read(&ledger).unwrap();
    let resp = pq_req(&c, reqwest::Method::PATCH, addr, &item_path)
        .body("{\"done\":true}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 428);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "precondition-required");
    assert_eq!(std::fs::read(&ledger).unwrap(), before);

    // A stale rev: 412 naming the current rev, file byte-identical.
    let resp = pq_req(&c, reqwest::Method::PATCH, addr, &item_path)
        .header("If-Match", "\"1\"")
        .body("{\"done\":true}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 412);
    assert_eq!(
        resp.headers().get("etag").and_then(|v| v.to_str().ok()),
        Some("\"2\"")
    );
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "prompts-stale");
    assert!(
        !text.contains(PQ_SENTINEL),
        "a problem body must not echo prompt text"
    );
    assert_eq!(std::fs::read(&ledger).unwrap(), before);

    // The current rev: 200 and rev + 1.
    let resp = pq_req(&c, reqwest::Method::PATCH, addr, &item_path)
        .header("If-Match", "\"2\"")
        .body("{\"done\":true,\"position\":9999}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers().get("etag").and_then(|v| v.to_str().ok()),
        Some("\"3\"")
    );
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["rev"], 3);
    assert_eq!(
        v["items"][1]["id"], first_id,
        "position clamps to the last slot"
    );
    assert!(v["items"][1]["done_at"].is_i64());
    let after_patch = std::fs::read(&ledger).unwrap();

    // Replaying the same rev: 412.
    let resp = pq_req(&c, reqwest::Method::PATCH, addr, &item_path)
        .header("If-Match", "\"2\"")
        .body("{\"done\":false}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 412);
    // DELETE with a stale rev: 412, nothing removed.
    let resp = pq_req(&c, reqwest::Method::DELETE, addr, &item_path)
        .header("If-Match", "\"2\"")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 412);
    assert_eq!(std::fs::read(&ledger).unwrap(), after_patch);

    // A no-op PATCH (already done) still needs the rev, bumps nothing.
    let resp = pq_req(&c, reqwest::Method::PATCH, addr, &item_path)
        .header("If-Match", "\"3\"")
        .body("{\"done\":true}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers().get("etag").and_then(|v| v.to_str().ok()),
        Some("\"3\"")
    );
    assert_eq!(std::fs::read(&ledger).unwrap(), after_patch);

    // Validation: empty PATCH, unknown field, bad text, bad ids, bad slug,
    // oversized body, malformed If-Match.
    let patch = |body: &'static str, id: &str| {
        pq_req(&c, reqwest::Method::PATCH, addr, &format!("/demo/{id}"))
            .header("If-Match", "\"3\"")
            .body(body)
            .send()
    };
    for (body, want, urn) in [
        ("{}", 400, "bad-request"),
        ("{\"nope\":1}", 400, "bad-request"),
        ("{\"text\":\"  \"}", 400, "bad-text"),
        ("{\"position\":-1}", 400, "bad-request"),
    ] {
        let resp = patch(body, &first_id).await.unwrap();
        assert_eq!(resp.status().as_u16(), want, "{body}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, urn);
    }
    assert_eq!(
        patch("{\"done\":false}", "q_000000000000")
            .await
            .unwrap()
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        patch("{\"done\":false}", "not-an-id")
            .await
            .unwrap()
            .status()
            .as_u16(),
        400
    );
    let resp = pq_req(&c, reqwest::Method::PATCH, addr, &item_path)
        .header("If-Match", "*")
        .body("{\"done\":false}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    let too_long = "a".repeat(65);
    for bad in ["A", "..%2fx", too_long.as_str()] {
        let resp = pq_req(&c, reqwest::Method::POST, addr, &format!("/{bad}"))
            .body("{\"text\":\"x\"}")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400, "slug {bad}");
    }
    let resp = pq_req(&c, reqwest::Method::POST, addr, "/demo")
        .body(format!("{{\"text\":\"{}\"}}", "a".repeat(16 * 1024)))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 413);
    // Text bounds over HTTP: 8192 passes (rev 4), 8193 is bad-text.
    let resp = pq_req(&c, reqwest::Method::POST, addr, "/demo")
        .body(format!("{{\"text\":\"{}\"}}", "a".repeat(8192)))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 201);
    let resp = pq_req(&c, reqwest::Method::POST, addr, "/demo")
        .body(format!("{{\"text\":\"{}\"}}", "a".repeat(8193)))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "bad-text");

    // DELETE: unknown item 404; without If-Match is allowed; the answer is
    // the queue.
    let resp = pq_req(&c, reqwest::Method::DELETE, addr, "/demo/q_000000000000")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    let resp = pq_req(&c, reqwest::Method::DELETE, addr, &item_path)
        .header("If-Match", "\"4\"")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["rev"], 5);
    assert!(v["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["id"] != first_id));

    // 100 items per project, done included: fill to the cap, then 409.
    for i in 0..(100 - 2) {
        let _ = pq_add(&c, addr, "full", &format!("p{i}")).await;
    }
    let _ = pq_add(&c, addr, "full", "p98").await;
    let _ = pq_add(&c, addr, "full", "p99").await;
    let resp = pq_req(&c, reqwest::Method::POST, addr, "/full")
        .body("{\"text\":\"over\"}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "queue-full");
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        0,
        "the queue never dials the runner"
    );
}

#[tokio::test]
async fn twenty_concurrent_adds_lose_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let mut tasks = Vec::new();
    for i in 0..20 {
        let c = c.clone();
        tasks.push(tokio::spawn(async move {
            pq_add(&c, addr, "race", &format!("item {i}")).await
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    let v: serde_json::Value = pq_get(&c, addr, "/race")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["rev"], 20, "every add bumped the revision exactly once");
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 20);
    let mut ids: Vec<&str> = items.iter().map(|i| i["id"].as_str().unwrap()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 20, "20 distinct ids");
    let mut texts: Vec<&str> = items.iter().map(|i| i["text"].as_str().unwrap()).collect();
    texts.sort();
    texts.dedup();
    assert_eq!(texts.len(), 20, "no lost write");
}

/// "Send when done" needs a session verified in the terminal: without one
/// nothing is marked, nothing is saved and no terminal is written to.
#[tokio::test]
async fn a_prompt_is_not_marked_for_a_terminal_without_a_session() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    for (arm, status, urn) in [
        (TERM_ID, 409, "term-unbound"),
        ("Not An Id", 400, "bad-request"),
    ] {
        let resp = pq_req(&c, reqwest::Method::POST, addr, "/demo")
            .body(serde_json::json!({ "text": PQ_SENTINEL, "arm": arm }).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), status);
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, urn);
        assert!(!text.contains(PQ_SENTINEL), "{text}");
    }
    assert!(find_file(tmp.path(), "demo.json").is_none());

    let v = pq_add(&c, addr, "demo", "a plain one").await;
    let id = v["items"][0]["id"].as_str().unwrap();
    assert!(v["items"][0].get("when_done").is_none(), "{v}");
    let path = format!("/demo/{id}/send");
    let resp = pq_req(&c, reqwest::Method::POST, addr, &path)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "prompt-not-marked");
    let marked: serde_json::Value = pq_get(&c, addr, "")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(marked, serde_json::json!({ "items": [] }));
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

/// PQUI carries: the 412 body names the current revision as a number, an
/// emptied queue removes its ledger file (rev back to 0), and prompt text that
/// looks like markup round-trips as data.
#[tokio::test]
async fn term_prompts_stale_body_has_typed_rev_and_emptying_removes_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();

    let tag = "kb-prompt";
    let hostile = format!("<img src=x onerror=alert(1)> <template id=\"{tag}\">x</template>");
    let hostile = hostile.as_str();
    let v = pq_add(&c, addr, "demo", hostile).await;
    assert_eq!(v["items"][0]["text"], hostile);
    let id = v["items"][0]["id"].as_str().unwrap().to_string();
    let item_path = format!("/demo/{id}");
    let ledger = pq_ledger(&tmp, "demo");

    // A stale PATCH: the typed numeric `rev` is in the problem body.
    let resp = pq_req(&c, reqwest::Method::PATCH, addr, &item_path)
        .header("If-Match", "\"0\"")
        .body("{\"done\":true}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 412);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["type"], "urn:kb:errors:prompts-stale");
    assert_eq!(body["rev"], 1, "typed numeric rev in the 412 body");
    assert_eq!(body["status"], 412);

    // Deleting the last item removes the ledger file; the next GET is rev 0.
    let resp = pq_req(&c, reqwest::Method::DELETE, addr, &item_path)
        .header("If-Match", "\"1\"")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["rev"], 0);
    assert_eq!(v["items"].as_array().unwrap().len(), 0);
    assert!(!ledger.exists(), "the emptied ledger file must be gone");
    let v: serde_json::Value = pq_get(&c, addr, "/demo")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["rev"], 0);
}

/// One SSE frame per durable mutation, `{project, rev}` only, no text; a
/// 412 and a no-op PATCH emit nothing.
#[tokio::test]
async fn term_prompts_emit_exactly_one_text_free_event_per_durable_mutation() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let mut stream = c
        .get(format!("{}/api/events?types=term.prompts", base_url(addr)))
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status().as_u16(), 200);
    let collector = tokio::spawn(async move {
        let mut raw = String::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(3000);
        loop {
            let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remain.is_zero() {
                break;
            }
            match tokio::time::timeout(remain, stream.chunk()).await {
                Ok(Ok(Some(b))) => raw.push_str(&String::from_utf8_lossy(&b)),
                _ => break,
            }
        }
        raw
    });

    let v = pq_add(&c, addr, "demo", PQ_SENTINEL).await; // rev 1
    let id = v["items"][0]["id"].as_str().unwrap().to_string();
    let path = format!("/demo/{id}");
    let ok = pq_req(&c, reqwest::Method::PATCH, addr, &path)
        .header("If-Match", "\"1\"")
        .body("{\"done\":true}") // rev 2
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status().as_u16(), 200);
    let stale = pq_req(&c, reqwest::Method::PATCH, addr, &path)
        .header("If-Match", "\"1\"")
        .body("{\"done\":false}") // 412: no event
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status().as_u16(), 412);
    let noop = pq_req(&c, reqwest::Method::PATCH, addr, &path)
        .header("If-Match", "\"2\"")
        .body("{\"done\":true}") // no-op: no event
        .send()
        .await
        .unwrap();
    assert_eq!(noop.status().as_u16(), 200);
    let del = pq_req(&c, reqwest::Method::DELETE, addr, &path)
        .send() // empties the queue: rev 0
        .await
        .unwrap();
    assert_eq!(del.status().as_u16(), 200);
    let refused = pq_req(&c, reqwest::Method::POST, addr, "/demo")
        .body("{\"text\":\"\"}") // 400: no event
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status().as_u16(), 400);

    let raw = collector.await.unwrap();
    assert!(
        !raw.contains(PQ_SENTINEL),
        "prompt text must never ride an event: {raw}"
    );
    let mut seen = Vec::new();
    for frame in raw.split("\n\n") {
        let mut event = "";
        let mut data = "";
        for line in frame.lines() {
            if let Some(v) = line.strip_prefix("event:") {
                event = v.trim();
            } else if let Some(v) = line.strip_prefix("data:") {
                data = v.trim();
            }
        }
        if event != "term.prompts" {
            continue;
        }
        let body: serde_json::Value = serde_json::from_str(data).unwrap();
        let payload = body["payload"].as_object().expect("payload object");
        let mut keys: Vec<&str> = payload.keys().map(|k| k.as_str()).collect();
        keys.sort();
        assert_eq!(keys, ["project", "rev"]);
        assert_eq!(payload["project"], "demo");
        seen.push(payload["rev"].as_u64().unwrap());
    }
    assert_eq!(
        seen,
        // The DELETE empties the queue: the ledger file is removed and the
        // event names rev 0 (clients treat any rev change as a reload).
        vec![1, 2, 0],
        "exactly one event per durable mutation: {raw}"
    );
}

// ---------------------------------------------------------------------------
// The saved launches — `/api/term-launches[/{id}]`, one daemon-owned list.
// Same gate and same store rules as the prompt queue; storing one never dials
// the runner.
// ---------------------------------------------------------------------------

const TL_SENTINEL: &str = "synthetic-launch-sentinel-88b2";
const TL_ITEM: &str = "l_0123456789ab";
const TL_BODY: &str = "{\"name\":\"demo\",\"harness\":\"claude\",\"cwd\":\"/srv/demo\"}";

fn tl_url(addr: std::net::SocketAddr, suffix: &str) -> String {
    format!("{}/api/term-launches{suffix}", base_url(addr))
}

/// A browser-shaped mutation: own Origin + intent + JSON.
fn tl_req(
    c: &reqwest::Client,
    method: reqwest::Method,
    addr: std::net::SocketAddr,
    suffix: &str,
) -> reqwest::RequestBuilder {
    c.request(method, tl_url(addr, suffix))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
}

/// The four routes as `(method, suffix, body)`, each otherwise acceptable.
fn tl_routes() -> Vec<(reqwest::Method, String, Option<&'static str>)> {
    vec![
        (reqwest::Method::GET, String::new(), None),
        (reqwest::Method::POST, String::new(), Some(TL_BODY)),
        (
            reqwest::Method::PATCH,
            format!("/{TL_ITEM}"),
            Some("{\"name\":\"other\"}"),
        ),
        (reqwest::Method::DELETE, format!("/{TL_ITEM}"), None),
    ]
}

fn tl_file(tmp: &tempfile::TempDir) -> Option<std::path::PathBuf> {
    find_file(tmp.path(), "term-launches.json")
}

#[tokio::test]
async fn disabled_by_default_returns_bodiless_404_on_every_term_launches_route() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(TerminalSection::default(), &fake, false).await;
    let c = client();
    for (m, suffix, body) in tl_routes() {
        let mut req = tl_req(&c, m.clone(), addr, &suffix).header("If-Match", "\"0\"");
        if let Some(b) = body {
            req = req.body(b);
        }
        let (status, text) = body_text(req.send().await.unwrap()).await;
        assert_eq!(status, 404, "{m} {suffix}");
        assert!(text.is_empty(), "{m} {suffix} must be bodiless, got {text}");
    }
    assert!(tl_file(&tmp).is_none(), "a disabled tier writes nothing");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn every_term_launches_route_enforces_intent_and_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let own = origin_header(addr);
    for (m, suffix, body) in tl_routes() {
        let send = |origin: Option<&str>, intent: Option<&str>| {
            let mut req = c
                .request(m.clone(), tl_url(addr, &suffix))
                .header("Content-Type", "application/json")
                .header("If-Match", "\"0\"");
            if let Some(o) = origin {
                req = req.header("Origin", o);
            }
            if let Some(i) = intent {
                req = req.header("x-kb-intent", i);
            }
            if let Some(b) = body {
                req = req.body(b);
            }
            req.send()
        };
        let refused = |resp: reqwest::Response, urn: &'static str| async move {
            let (status, text) = body_text(resp).await;
            assert_eq!(status, 403, "{urn}: {text}");
            assert_problem(&text, urn);
        };
        for intent in [None, Some("nope")] {
            let resp = send(Some(&own), intent).await.unwrap();
            refused(resp, "terminal-intent-required").await;
        }
        let resp = send(Some("https://evil.example"), Some("terminal"))
            .await
            .unwrap();
        refused(resp, "origin-refused").await;
        // Without an Origin only the same-origin GET is admitted.
        let resp = send(None, Some("terminal")).await.unwrap();
        if m == reqwest::Method::GET {
            assert_eq!(resp.status().as_u16(), 200);
        } else {
            refused(resp, "terminal-origin-refused").await;
        }
    }
    assert!(tl_file(&tmp).is_none(), "a refused request writes nothing");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn term_launches_refuse_token_callers() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let c = client();
    for (m, suffix, body) in tl_routes() {
        // The SPA-shaped request is otherwise perfect.
        let mut req = tl_req(&c, m.clone(), addr, &suffix)
            .header("If-Match", "\"0\"")
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
        if let Some(b) = body {
            req = req.body(b);
        }
        let (status, text) = body_text(req.send().await.unwrap()).await;
        assert_eq!(status, 403, "{m} {suffix} via bearer");
        assert_problem(&text, "terminal-token-refused");
    }
    assert!(tl_file(&tmp).is_none());
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn term_launches_if_match_flow_and_bounds_over_http() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let etag = |r: &reqwest::Response| {
        r.headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };

    let resp = tl_req(&c, reqwest::Method::GET, addr, "")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(etag(&resp).as_deref(), Some("\"0\""));
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v, serde_json::json!({ "rev": 0, "items": [] }));
    assert!(tl_file(&tmp).is_none(), "a GET creates no file");

    let resp = tl_req(&c, reqwest::Method::POST, addr, "")
        .body(
            serde_json::json!({
                "name": "demo", "harness": "claude", "cwd": "/srv/demo",
                "renderer": "fullscreen", "prompt": TL_SENTINEL,
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 201);
    assert_eq!(etag(&resp).as_deref(), Some("\"1\""));
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["items"][0]["prompt"], TL_SENTINEL);
    let path = format!("/{}", v["items"][0]["id"].as_str().unwrap());
    let before = std::fs::read(tl_file(&tmp).expect("the file")).unwrap();

    let patch = |if_match: Option<&'static str>, body: &'static str, path: &str| {
        let mut req = tl_req(&c, reqwest::Method::PATCH, addr, path).body(body);
        if let Some(v) = if_match {
            req = req.header("If-Match", v);
        }
        req.send()
    };
    let resp = patch(None, "{\"name\":\"x\"}", &path).await.unwrap();
    let (status, text) = body_text(resp).await;
    assert_eq!(status, 428);
    assert_problem(&text, "precondition-required");

    let resp = patch(Some("\"0\""), "{\"name\":\"x\"}", &path)
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 412);
    assert_eq!(etag(&resp).as_deref(), Some("\"1\""));
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "launches-stale");
    assert!(!text.contains(TL_SENTINEL));
    let body: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(body["rev"], 1, "a typed numeric rev in the 412 body");

    for (body, urn) in [
        ("{}", "bad-request"),
        ("{\"nope\":1}", "bad-request"),
        ("{\"name\":\" \"}", "bad-launch"),
        ("{\"cwd\":\"relative\"}", "bad-launch"),
        ("{\"harness\":\"bash\"}", "bad-launch"),
        ("{\"prompt\":\"a\\nb\"}", "bad-launch"),
    ] {
        let resp = patch(Some("\"1\""), body, &path).await.unwrap();
        let (status, text) = body_text(resp).await;
        assert_eq!(status, 400, "{body}");
        assert_problem(&text, urn);
    }
    let resp = patch(Some("\"1\""), "{\"name\":\"x\"}", "/not-an-id")
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    let resp = patch(Some("\"1\""), "{\"name\":\"x\"}", "/l_000000000000")
        .await
        .unwrap();
    let (status, text) = body_text(resp).await;
    assert_eq!(status, 404);
    assert_problem(&text, "launch-not-found");
    assert_eq!(std::fs::read(tl_file(&tmp).unwrap()).unwrap(), before);

    let resp = patch(Some("\"1\""), "{\"name\":\"x\"}", &path)
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(etag(&resp).as_deref(), Some("\"2\""));

    // DELETE honours a stale If-Match, and works without one.
    let resp = tl_req(&c, reqwest::Method::DELETE, addr, &path)
        .header("If-Match", "\"1\"")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 412);
    let resp = tl_req(&c, reqwest::Method::DELETE, addr, &path)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v, serde_json::json!({ "rev": 3, "items": [] }));

    // Fifty fit; the next is refused.
    for i in 0..51 {
        let resp = tl_req(&c, reqwest::Method::POST, addr, "")
            .body(TL_BODY)
            .send()
            .await
            .unwrap();
        let (status, text) = body_text(resp).await;
        if i < 50 {
            assert_eq!(status, 201, "{i}: {text}");
        } else {
            assert_eq!(status, 409);
            assert_problem(&text, "launches-full");
        }
    }
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        0,
        "saving a launch never dials the runner"
    );
}

// ---------------------------------------------------------------------------
// The folder of a new project, `POST /api/term-folders`. What may be made is
// kb-term's (`tests/runner_folder.rs`); these are the gate, what is refused
// before the runner is asked, and what its answers become.
// ---------------------------------------------------------------------------

fn make_folder(addr: std::net::SocketAddr, body: &str) -> reqwest::RequestBuilder {
    client()
        .post(format!("{}/api/term-folders", base_url(addr)))
        .header("Content-Type", "application/json")
        .body(body.to_string())
}

#[tokio::test]
async fn a_refused_folder_never_dials_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let good = "{\"parent\":\"~\",\"name\":\"garden\",\"git\":true}";
    let (_off, addr) = boot(TerminalSection::default(), &fake, false).await;
    let resp = make_folder(addr, good)
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);

    let (_on, addr) = boot(enabled_terminal(), &fake, true).await;
    let own = origin_header(addr);
    let token = format!("Bearer {FIXTURE_TOKEN}");
    for (headers, refusal) in [
        // This client is on loopback: that alone opens nothing.
        (vec![("Origin", own.as_str())], "terminal-intent-required"),
        (vec![("x-kb-intent", "terminal")], "terminal-origin-refused"),
        (
            vec![
                ("Origin", own.as_str()),
                ("x-kb-intent", "terminal"),
                ("Authorization", token.as_str()),
            ],
            "terminal-token-refused",
        ),
    ] {
        // The body is no JSON: the gate answers before anything reads it.
        let mut req = make_folder(addr, "no json");
        for (name, value) in headers {
            req = req.header(name, value);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{refusal}");
        assert_problem(&body_text(resp).await.1, refusal);
    }
    let long = format!("{{\"parent\":\"~\",\"name\":\"{}\"}}", "n".repeat(513));
    for body in [
        "",
        "{}",
        "{\"parent\":\"~\"}",
        "{\"parent\":\"\",\"name\":\"garden\"}",
        "{\"parent\":\"~\",\"name\":\"a\\nb\"}",
        "{\"parent\":\"~\",\"name\":\"garden\",\"mode\":\"0777\"}",
        long.as_str(),
    ] {
        let resp = make_folder(addr, body)
            .header("Origin", own.as_str())
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{body}");
    }

    // Where nothing may be started, no folder is made either.
    let no_starts = TerminalSection {
        max_terms: Some(0),
        ..enabled_terminal()
    };
    let (_none, addr) = boot(no_starts, &fake, false).await;
    let resp = make_folder(addr, good)
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 429);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_folder_is_one_runner_request_and_its_answers_are_told_apart() {
    let made = |created: bool, git: &str| {
        let path = "/home/me/garden";
        serde_json::json!({"path": path, "created": created, "git": git})
    };
    let too_old = "bad request: unknown variant `make_folder`, expected one of `list`, `launch`";
    let urn = |tail: &str| serde_json::json!(format!("urn:kb:errors:terminal-{tail}"));
    for (reply, status, want) in [
        (
            ok_reply(&made(true, "made").to_string()),
            201,
            made(true, "made"),
        ),
        (
            ok_reply(&made(true, "failed").to_string()),
            201,
            made(true, "failed"),
        ),
        (
            ok_reply(&made(false, "off").to_string()),
            200,
            made(false, "off"),
        ),
        (ok_reply("{\"path\":1}"), 502, urn("bad-reply")),
        (
            err_reply("not-found", "the folder it goes in is not there"),
            404,
            urn("not-found"),
        ),
        (
            err_reply("bad-request", "this name cannot be the name of a folder"),
            400,
            serde_json::json!("urn:kb:errors:bad-request"),
        ),
        (
            err_reply("bad-request", too_old),
            409,
            urn("runner-too-old"),
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let replies = [("make_folder".to_string(), reply)].into();
        let fake = spawn_fake(tmp.path(), replies);
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let resp = make_folder(addr, "{\"parent\":\"~\",\"name\":\"garden\",\"git\":true}")
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), status, "{want}");
        assert_eq!(resp.headers()["cache-control"], "no-store");
        let answer: serde_json::Value = resp.json().await.unwrap();
        let got = if status < 300 {
            &answer
        } else {
            &answer["type"]
        };
        assert_eq!(*got, want);
        assert_eq!(
            fake.reqs.lock().unwrap().as_slice(),
            [
                serde_json::json!({"op": "make_folder", "parent": "~", "name": "garden", "git": true})
            ]
        );
    }
}

// ---------------------------------------------------------------------------
// A separate copy of a project, `/api/term-copies`. What is made is kb-term's
// (`tests/runner_own_copy.rs`); these are the gate, what is refused before the
// runner is asked, and what its answers become.
// ---------------------------------------------------------------------------

const COPY_BODY: &str = "{\"cwd\":\"/w/garden\",\"name\":\"login\",\"key\":\"0f2ced58-12fa\"}";

fn copy_request(addr: std::net::SocketAddr, body: Option<&str>) -> reqwest::RequestBuilder {
    let url = format!("{}/api/term-copies", base_url(addr));
    match body {
        Some(body) => client()
            .post(url)
            .header("Content-Type", "application/json")
            .body(body.to_string()),
        None => client().get(format!("{url}?cwd=%2Fw%2Fgarden&name=login")),
    }
}

// invariant:4 the plan and the making of a copy are of the terminal tier
#[tokio::test]
async fn a_refused_copy_never_dials_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_off, addr) = boot(TerminalSection::default(), &fake, false).await;
    for body in [None, Some(COPY_BODY)] {
        let resp = copy_request(addr, body)
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 404);
    }

    let (_on, addr) = boot(enabled_terminal(), &fake, true).await;
    let own = origin_header(addr);
    let token = format!("Bearer {FIXTURE_TOKEN}");
    // The body is no JSON: the gate answers before anything reads it.
    for body in [None, Some("no json")] {
        for (headers, refusal) in [
            (vec![("Origin", own.as_str())], "terminal-intent-required"),
            (
                vec![
                    ("Origin", "http://elsewhere.invalid"),
                    ("x-kb-intent", "terminal"),
                ],
                // The check for every route may answer before the terminal's own.
                "origin-refused",
            ),
            (
                vec![
                    ("Origin", own.as_str()),
                    ("x-kb-intent", "terminal"),
                    ("Authorization", token.as_str()),
                ],
                "terminal-token-refused",
            ),
        ] {
            let mut req = copy_request(addr, body);
            for (name, value) in headers {
                req = req.header(name, value);
            }
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 403, "{refusal}");
            assert_problem(&body_text(resp).await.1, refusal);
        }
    }
    // No Origin passes the check for every route: the terminal's own gate refuses it.
    let resp = copy_request(addr, Some("no json"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    assert_problem(&body_text(resp).await.1, "terminal-origin-refused");
    for body in [
        "{}",
        "{\"cwd\":\"/w/garden\"}",
        "{\"cwd\":\"w\",\"key\":\"0f2ced58-12fa\"}",
        "{\"cwd\":\"/w\",\"key\":\"0f2ced58-12fa\",\"name\":\"a\\nb\"}",
        "{\"cwd\":\"/w\",\"key\":\"0f2ced58-12fa\",\"branch\":\"main\"}",
    ] {
        let resp = copy_request(addr, Some(body))
            .header("Origin", own.as_str())
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{body}");
    }

    // Where nothing may be started, no copy is made either.
    let no_starts = TerminalSection {
        max_terms: Some(0),
        ..enabled_terminal()
    };
    let (_none, addr) = boot(no_starts, &fake, false).await;
    let resp = copy_request(addr, Some(COPY_BODY))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 429);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_copy_is_one_runner_request_and_its_answers_are_told_apart() {
    let copy = |state: &str| {
        let folder = "/w/.worktrees/garden/login";
        serde_json::json!({"state": state, "folder": folder, "local_notes": false})
    };
    let old = |op: &str| format!("bad request: unknown variant `{op}`, expected one of `list`");
    let plan =
        serde_json::json!({"state": "ready", "main": "/w/garden", "name": "login", "from": "main"});
    let too_old = serde_json::json!({"state": "runner-too-old"});
    let asks = serde_json::json!({"op": "copy_plan", "cwd": "/w/garden", "name": "login"});
    let makes = serde_json::json!(
        {"op": "make_copy", "cwd": "/w/garden", "name": "login", "key": "0f2ced58-12fa"}
    );
    let urn = |tail: &str| serde_json::json!(format!("urn:kb:errors:terminal-{tail}"));
    for (op, reply, status, want) in [
        ("copy_plan", ok_reply(&plan.to_string()), 200, plan.clone()),
        (
            "copy_plan",
            err_reply("bad-request", &old("copy_plan")),
            200,
            too_old,
        ),
        (
            "copy_plan",
            err_reply("not-found", "the folder is gone"),
            404,
            urn("not-found"),
        ),
        (
            "make_copy",
            ok_reply(&copy("made").to_string()),
            201,
            copy("made"),
        ),
        (
            "make_copy",
            ok_reply(&copy("making").to_string()),
            202,
            copy("making"),
        ),
        (
            "make_copy",
            ok_reply(&copy("failed").to_string()),
            200,
            copy("failed"),
        ),
        (
            "make_copy",
            ok_reply("{\"state\":1}"),
            502,
            urn("bad-reply"),
        ),
        (
            "make_copy",
            err_reply("bad-request", &old("make_copy")),
            409,
            urn("runner-too-old"),
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), [(op.to_string(), reply)].into());
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let makes_one = op == "make_copy";
        let resp = copy_request(addr, makes_one.then_some(COPY_BODY))
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), status, "{want}");
        assert_eq!(resp.headers()["cache-control"], "no-store");
        let answer: serde_json::Value = resp.json().await.unwrap();
        let got = if status < 300 {
            &answer
        } else {
            &answer["type"]
        };
        assert_eq!(*got, want);
        let sent = if makes_one { &makes } else { &asks };
        assert_eq!(
            fake.reqs.lock().unwrap().as_slice(),
            std::slice::from_ref(sent)
        );
    }
}

// ---------------------------------------------------------------------------
// A new project from a repository, `/api/term-clones`. The clone is kb-term's
// (`tests/runner_from_repo.rs`); these are the gate, what is refused before the
// runner is asked, what its answers become, and the session that starts by itself.
// ---------------------------------------------------------------------------

const CLONE_BODY: &str = r#"{"key":"0f2ced58-12fa","address":"acme/garden","parent":"/w","name":"garden","launch":{"harness":"claude"},"message":"Read the README."}"#;

/// Each route: its path, a body, and the request it is at the runner.
fn clone_routes() -> Vec<(&'static str, Option<&'static str>, serde_json::Value)> {
    vec![
        (
            "/api/term-clones",
            None,
            serde_json::json!({"op": "clones"}),
        ),
        (
            "/api/term-clones/mine",
            None,
            serde_json::json!({"op": "my_repos"}),
        ),
        (
            "/api/term-clones/look",
            Some(r#"{"address":"acme/garden","parent":"/w"}"#),
            serde_json::json!({"op": "clone_look", "address": "acme/garden", "parent": "/w"}),
        ),
        (
            "/api/term-clones",
            Some(CLONE_BODY),
            serde_json::json!({
                "op": "make_clone", "key": "0f2ced58-12fa", "address": "acme/garden",
                "parent": "/w", "name": "garden", "latest": false, "modules": false,
                "harness": "claude", "launch": "{\"harness\":\"claude\"}",
                "message": "Read the README.",
            }),
        ),
        (
            "/api/term-clones/0f2ced58-12fa",
            Some(r#"{"do":"stop"}"#),
            serde_json::json!({"op": "clone_act", "key": "0f2ced58-12fa", "act": {"do": "stop"}}),
        ),
    ]
}

fn clone_row(state: &str, waits: bool) -> serde_json::Value {
    serde_json::json!({
        "key": "0f2ced58-12fa", "state": state, "label": "acme/garden",
        "address": "https://github.com/acme/garden", "harness": "claude",
        "folder": "/w/garden", "latest": false, "modules": false, "large": false,
        "waits": waits, "message": true,
    })
}

fn clone_request(
    addr: std::net::SocketAddr,
    path: &str,
    body: Option<&str>,
) -> reqwest::RequestBuilder {
    let url = format!("{}{path}", base_url(addr));
    match body {
        Some(body) => client()
            .post(url)
            .header("Content-Type", "application/json")
            .body(body.to_string()),
        None => client().get(url),
    }
}

async fn clone_send(
    addr: std::net::SocketAddr,
    path: &str,
    body: Option<&str>,
) -> reqwest::Response {
    clone_request(addr, path, body)
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap()
}

// invariant:4 a repository is fetched for the operator's own browser alone
#[tokio::test]
async fn a_refused_clone_never_dials_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_off, off) = boot(TerminalSection::default(), &fake, false).await;
    let (_on, addr) = boot(enabled_terminal(), &fake, true).await;
    let own = origin_header(addr);
    let token = format!("Bearer {FIXTURE_TOKEN}");
    let mut routes: Vec<(&str, Option<&str>)> = clone_routes()
        .into_iter()
        // The gate answers before anything reads the body.
        .map(|(path, body, _)| (path, body.map(|_| "no json")))
        .collect();
    routes.push(("/api/terms/abcd1234/first-message", Some("no json")));
    for (path, body) in routes {
        assert_eq!(clone_send(off, path, body).await.status().as_u16(), 404);
        for (headers, refusal) in [
            (vec![("Origin", own.as_str())], "terminal-intent-required"),
            (
                vec![
                    ("Origin", own.as_str()),
                    ("x-kb-intent", "terminal"),
                    ("Authorization", token.as_str()),
                ],
                "terminal-token-refused",
            ),
        ] {
            let mut req = clone_request(addr, path, body);
            for (name, value) in headers {
                req = req.header(name, value);
            }
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 403, "{path} {refusal}");
            assert_problem(&body_text(resp).await.1, refusal);
        }
    }

    for (path, body) in [
        ("/api/term-clones", "{}"),
        (
            "/api/term-clones",
            r#"{"key":"0f2ced58-12fa","address":"a/b","parent":"/w","name":"b","launch":{"harness":"sh"}}"#,
        ),
        (
            "/api/term-clones",
            r#"{"key":"0f2ced58-12fa","address":"a/b","parent":"/w","name":"b","launch":{"harness":"claude","argv":["sh"]}}"#,
        ),
        (
            "/api/term-clones",
            r#"{"key":"0f2ced58-12fa","address":"a\nb","parent":"/w","name":"b","launch":{"harness":"claude"}}"#,
        ),
        ("/api/term-clones/look", r#"{"address":"a/b"}"#),
        // What only the daemon says to the runner.
        ("/api/term-clones/0f2ced58-12fa", r#"{"do":"take"}"#),
        ("/api/terms/abcd1234/first-message", r#"{"page":"p"}"#),
    ] {
        let resp = clone_send(addr, path, Some(body)).await;
        assert_eq!(resp.status().as_u16(), 400, "{body}");
    }

    // Where nothing may be started, nothing is fetched either.
    let no_starts = TerminalSection {
        max_terms: Some(0),
        ..enabled_terminal()
    };
    let (_none, addr) = boot(no_starts, &fake, false).await;
    let resp = clone_send(addr, "/api/term-clones", Some(CLONE_BODY)).await;
    assert_eq!(resp.status().as_u16(), 429);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn each_clone_route_is_one_runner_request_and_an_older_runner_is_told_apart() {
    for (path, body, sent) in clone_routes() {
        let op = sent["op"].as_str().unwrap().to_string();
        let row = clone_row("failed", false);
        let data = match op.as_str() {
            "clones" => serde_json::json!({"clones": [row]}),
            "my_repos" => serde_json::json!({"state": "signed-out", "repos": []}),
            "clone_look" => serde_json::json!({"state": "password"}),
            "clone_act" => serde_json::json!({"row": row}),
            _ => row.clone(),
        };
        let want = if op == "clone_act" { row } else { data.clone() };
        let old = format!("bad request: unknown variant `{op}`, expected one of `list`");
        for (reply, status) in [
            (ok_reply(&data.to_string()), 200),
            (err_reply("bad-request", &old), 409),
            (err_reply("bad-request", "bad clone key"), 400),
            (ok_reply("{\"state\":1}"), 502),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let fake = spawn_fake(tmp.path(), [(op.clone(), reply)].into());
            let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
            let resp = clone_send(addr, path, body).await;
            assert_eq!(resp.status().as_u16(), status, "{op}");
            assert_eq!(resp.headers()["cache-control"], "no-store");
            let answer: serde_json::Value = resp.json().await.unwrap();
            if status == 200 {
                assert_eq!(answer, want, "{op}");
            }
            if status == 409 {
                assert_eq!(answer["type"], "urn:kb:errors:terminal-runner-too-old");
            }
            // The task that starts the sessions may ask how far they are afterwards.
            assert_eq!(fake.reqs.lock().unwrap()[0], sent);
        }
    }
}

#[tokio::test]
async fn the_session_of_a_fetched_repository_starts_with_no_page_open() {
    let taken = serde_json::json!({
        "row": clone_row("made", false),
        "launch": r#"{"harness":"claude","model":"opus"}"#,
    });
    let replies = [
        (
            "make_clone",
            ok_reply(&clone_row("making", true).to_string()),
        ),
        (
            "clones",
            ok_reply(&serde_json::json!({"clones": [clone_row("made", true)]}).to_string()),
        ),
        ("clone_act", ok_reply(&taken.to_string())),
        ("list", ok_reply("[]")),
        ("launch", ok_reply(r#"{"id":"abcd1234"}"#)),
    ];
    let tmp = tempfile::tempdir().unwrap();
    let replies = replies.map(|(op, reply)| (op.to_string(), reply));
    let fake = spawn_fake(tmp.path(), replies.into());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let resp = clone_send(addr, "/api/term-clones", Some(CLONE_BODY)).await;
    assert_eq!(resp.status().as_u16(), 202);

    let find = |op: &str, what: &str| {
        let reqs = fake.reqs.lock().unwrap();
        let is_it = |r: &&serde_json::Value| r["op"] == op && r.to_string().contains(what);
        reqs.iter().find(is_it).cloned()
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let started = loop {
        if let Some(started) = find("clone_act", "started") {
            break started;
        }
        assert!(std::time::Instant::now() < until, "no session started");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(
        started["act"],
        serde_json::json!({"do": "started", "term": "abcd1234"})
    );
    let launch = find("launch", "").expect("a launch");
    assert_eq!(launch["cwd"], "/w/garden");
    assert_eq!(launch["harness"], "claude");
    assert_eq!(launch["model"], "opus");
}

// ---------------------------------------------------------------------------
// The projects the operator works on — `GET /api/term-starts`. What is in it is
// unit-tested (`kb_core::sessions::starts`); these are the gate and one answer.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn term_starts_is_terminal_tier_and_the_gate_answers_first() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let intent = ("x-kb-intent", "terminal");
    let (_off, addr) = boot(TerminalSection::default(), &fake, false).await;
    let resp = client()
        .get(format!("{}/api/term-starts", base_url(addr)))
        .header(intent.0, intent.1)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    assert_eq!(body_text(resp).await.1, "");

    let (_on, addr) = boot(enabled_terminal(), &fake, true).await;
    let token = format!("Bearer {FIXTURE_TOKEN}");
    for (headers, urn) in [
        // This client is on loopback: that alone opens nothing.
        (vec![], "terminal-intent-required"),
        (
            vec![intent, ("Origin", "https://evil.example")],
            "terminal-origin-refused",
        ),
        (
            vec![intent, ("Authorization", token.as_str())],
            "terminal-token-refused",
        ),
    ] {
        let mut req = client().get(format!("{}/api/term-starts", base_url(addr)));
        for (name, value) in headers {
            req = req.header(name, value);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{urn}");
        assert_problem(&body_text(resp).await.1, urn);
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn term_starts_names_each_project_once_and_what_runs_there() {
    use kb_core::storage::sqlite::{Db, SessionRow};
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (home, addr) = boot(enabled_terminal(), &fake, false).await;
    let now = chrono::Utc::now().timestamp();
    let name = home.path().file_name().unwrap().to_string_lossy();
    let paths = KbPaths::rooted_at(home.path(), format!("test-{name}"));
    let mut db = Db::open(&paths.kb_sqlite(&KbName::new("smoke").unwrap())).unwrap();
    let mut put = |id: &str, folder: &str, harness: &str, days: i64, turns: u32| {
        db.sessions_upsert(&SessionRow {
            artifact_id: format!("art-{id}"),
            session_id: id.into(),
            started_at: now - days * 86_400,
            ended_at: now - days * 86_400 + 60,
            source_relative: format!("sessions/session-{id}.html"),
            harness: harness.into(),
            cwd: Some(folder.into()),
            project_slug: folder.rsplit('/').next().map(str::to_string),
            title: Some(format!("Title of {id}")),
            user_turns: turns,
            ..Default::default()
        })
        .unwrap();
    };
    put("s-water", "/w/garden", "omp", 1, 4);
    put("s-beds", "/w/garden", "omp", 2, 4);
    put("s-shelves", "/w/kitchen", "claude", 3, 2);
    put("s-once", "/w/once", "claude", 0, 1);
    put("s-try", "/tmp/try", "claude", 0, 9);
    let beat = serde_json::json!({
        "v": 1, "session_id": "s-water", "harness": "omp", "event": "start",
        "at": now.to_string(), "cwd": "/w/garden", "detail": {},
    });
    let resp = client()
        .post(format!("{}/api/sessions/beat", base_url(addr)))
        .json(&beat)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);

    let resp = client()
        .get(format!("{}/api/term-starts", base_url(addr)))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(resp.headers()["cache-control"], "no-store");
    let got: serde_json::Value = resp.json().await.unwrap();
    let projects = got["projects"].as_array().unwrap();
    let short: Vec<serde_json::Value> = projects
        .iter()
        .map(|p| {
            serde_json::json!([
                p["name"],
                p["cwd"],
                p["harness"],
                p["starts_30d"],
                p["last"]["name"],
                p["last"]["running"],
            ])
        })
        .collect();
    assert_eq!(
        short,
        [
            serde_json::json!(["garden", "/w/garden", "omp", 2, "Title of s-water", true]),
            serde_json::json!([
                "kitchen",
                "/w/kitchen",
                "claude",
                1,
                "Title of s-shelves",
                false
            ]),
        ]
    );
    assert_eq!(got["last_harness"], "omp");
    // The one question that all pages share: who holds a session.
    assert_eq!(fake.conns.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------
// When each session was last looked at — `/api/term-looked`. Same gate; the
// newest look wins, and the runner is never dialled.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn term_looked_has_the_gate_of_the_tier() {
    let url = |addr| format!("{}/api/term-looked", base_url(addr));
    let body = "{\"looks\":[{\"session\":\"s-1\",\"at\":5,\"turn\":null}]}";
    let pulls = |addr| format!("{}/api/term-pulls", base_url(addr));
    let rules = |addr| format!("{}/api/term-rules", base_url(addr));
    let rule = r#"{"project":null,"text":"x"}"#;
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let c = client();

    let (off, addr) = boot(TerminalSection::default(), &fake, false).await;
    for req in [
        c.get(url(addr)),
        c.post(url(addr)).body(body),
        c.get(pulls(addr)),
        c.get(rules(addr)),
        c.put(rules(addr)).header("If-Match", "0").body(rule),
    ] {
        let req = req
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal");
        let (status, text) = body_text(req.send().await.unwrap()).await;
        assert_eq!((status, text.as_str()), (404, ""));
    }
    assert!(find_file(off.path(), "term-looked.json").is_none());

    for (bearer, urn) in [
        (false, "terminal-intent-required"),
        (true, "terminal-token-refused"),
    ] {
        let (on, addr) = boot(enabled_terminal(), &fake, bearer).await;
        for req in [
            c.get(url(addr)),
            c.post(url(addr)).body(body),
            c.get(pulls(addr)),
            c.get(rules(addr)),
            c.put(rules(addr)).header("If-Match", "0").body(rule),
        ] {
            let mut req = req.header("Origin", origin_header(addr));
            if bearer {
                req = req
                    .header("x-kb-intent", "terminal")
                    .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
            }
            let (status, text) = body_text(req.send().await.unwrap()).await;
            assert_eq!(status, 403, "{urn}: {text}");
            assert_problem(&text, urn);
        }
        assert!(find_file(on.path(), "term-looked.json").is_none());
        assert!(find_file(on.path(), "term-rules.json").is_none());
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_look_on_one_device_is_in_the_list_of_the_other_and_can_be_taken_back() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let url = format!("{}/api/term-looked", base_url(addr));
    let post = |body: serde_json::Value| {
        c.post(&url)
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
    };
    let look = |at: i64| serde_json::json!({"session": "s-1", "at": at, "turn": "t-0a1b2c"});
    let mut stream = c
        .get(format!("{}/api/events?types=term.looked", base_url(addr)))
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status().as_u16(), 200);

    for (body, rev, at) in [
        (serde_json::json!({"looks": [look(20)]}), 1, 20),
        // Older than the one that is kept: nothing changes.
        (serde_json::json!({"looks": [look(10)]}), 1, 20),
        (serde_json::json!({"looks": [look(30)]}), 2, 30),
        (
            serde_json::json!({"undo": [{"session": "s-1", "at": 30, "was": look(20)}]}),
            3,
            20,
        ),
    ] {
        let resp = post(body.clone()).await.unwrap();
        assert_eq!(resp.status().as_u16(), 200, "{body}");
        let v: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(v, serde_json::json!({"rev": rev, "looks": [look(at)]}));
    }
    let list: serde_json::Value = c
        .get(&url)
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list, serde_json::json!({"rev": 3, "looks": [look(20)]}));

    for body in [
        serde_json::json!({"looks": [{"session": "s 1", "at": 5, "turn": null}]}),
        serde_json::json!({"looks": [{"session": "s-1", "at": 5, "turn": "some words"}]}),
        serde_json::json!({"looks": [{"session": "s-1", "at": 0, "turn": null}]}),
    ] {
        let (status, text) = body_text(post(body.clone()).await.unwrap()).await;
        assert_eq!(status, 400, "{body}");
        assert_problem(&text, "bad-look");
        assert!(!text.contains("words"));
    }

    // One event per change, with the revision only.
    let mut raw = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while !(raw.contains("\"rev\":3") && raw.ends_with("\n\n")) {
        match tokio::time::timeout_at(deadline, stream.chunk()).await {
            Ok(Ok(Some(b))) => raw.push_str(&String::from_utf8_lossy(&b)),
            other => panic!("the stream ended early ({other:?}): {raw}"),
        }
    }
    let payloads: Vec<serde_json::Value> = raw
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<serde_json::Value>(data.trim()).ok())
        .map(|event| event["payload"].clone())
        .filter(|payload| payload["rev"].is_number())
        .collect();
    assert_eq!(
        payloads,
        [
            serde_json::json!({"rev": 1}),
            serde_json::json!({"rev": 2}),
            serde_json::json!({"rev": 3})
        ]
    );
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

/// One SSE frame per durable mutation, `{rev}` only; a 412 and a no-op PATCH
/// emit nothing.
#[tokio::test]
async fn term_launches_emit_exactly_one_text_free_event_per_durable_mutation() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let mut stream = c
        .get(format!("{}/api/events?types=term.launches", base_url(addr)))
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status().as_u16(), 200);

    let v: serde_json::Value = tl_req(&c, reqwest::Method::POST, addr, "")
        .body(
            serde_json::json!({
                "name": TL_SENTINEL, "harness": "claude",
                "cwd": format!("/srv/{TL_SENTINEL}"), "prompt": TL_SENTINEL,
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let path = format!("/{}", v["items"][0]["id"].as_str().unwrap());
    let rename = "{\"name\":\"demo\"}";
    for (if_match, want) in [("\"1\"", 200), ("\"1\"", 412), ("\"2\"", 200)] {
        let resp = tl_req(&c, reqwest::Method::PATCH, addr, &path)
            .header("If-Match", if_match)
            .body(rename)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), want);
    }
    let resp = tl_req(&c, reqwest::Method::DELETE, addr, &path)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);

    // Read until the last mutation's event: whatever came before it is all
    // that the others emitted.
    let mut raw = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while !(raw.contains("\"rev\":3") && raw.ends_with("\n\n")) {
        match tokio::time::timeout_at(deadline, stream.chunk()).await {
            Ok(Ok(Some(b))) => raw.push_str(&String::from_utf8_lossy(&b)),
            other => panic!("the stream ended early ({other:?}): {raw}"),
        }
    }
    let payloads: Vec<serde_json::Value> = raw
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<serde_json::Value>(data.trim()).ok())
        .map(|event| event["payload"].clone())
        .filter(|payload| payload["rev"].is_number())
        .collect();
    assert_eq!(
        payloads,
        [
            serde_json::json!({"rev": 1}),
            serde_json::json!({"rev": 2}),
            serde_json::json!({"rev": 3}),
        ],
        "one event per durable mutation: {raw}"
    );
    assert!(!raw.contains(TL_SENTINEL), "text on an event: {raw}");
}

// ---------------------------------------------------------------------------
// The devices that get push messages — `/api/term-push[/{id}[/test]]` and the
// quiet hours, `/api/term-push/quiet`. Same gate; registering one dials neither
// the runner nor a push service.
// ---------------------------------------------------------------------------

const TP_ITEM: &str = "d_0123456789ab";
const TP_ENDPOINT: &str = "https://push.example.net/synthetic-capability-51aa";

fn tp_body(endpoint: &str, finished: bool) -> String {
    serde_json::json!({
        "name": "Synthetic phone",
        "endpoint": endpoint,
        "p256dh": "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        "auth": "BTBZMqHH6r4Tts7J_aSIgg",
        "finished": finished,
    })
    .to_string()
}

fn tp_req(
    c: &reqwest::Client,
    method: reqwest::Method,
    addr: std::net::SocketAddr,
    suffix: &str,
) -> reqwest::RequestBuilder {
    c.request(method, format!("{}/api/term-push{suffix}", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
}

const TP_NIGHT: &str = r#"{"on":true,"from":1380,"to":420,"questions":false}"#;

/// The five routes as `(method, suffix, body)`, each otherwise acceptable.
fn tp_routes() -> Vec<(reqwest::Method, String, String)> {
    vec![
        (reqwest::Method::GET, String::new(), String::new()),
        (
            reqwest::Method::POST,
            String::new(),
            tp_body(TP_ENDPOINT, false),
        ),
        (reqwest::Method::PUT, "/quiet".into(), TP_NIGHT.into()),
        (
            reqwest::Method::DELETE,
            format!("/{TP_ITEM}"),
            String::new(),
        ),
        (
            reqwest::Method::POST,
            format!("/{TP_ITEM}/test"),
            "{}".into(),
        ),
    ]
}

#[tokio::test]
async fn term_push_routes_are_terminal_tier_and_a_refused_one_writes_nothing() {
    let c = client();
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());

    let (off, addr) = boot(TerminalSection::default(), &fake, false).await;
    for (m, suffix, body) in tp_routes() {
        let resp = tp_req(&c, m.clone(), addr, &suffix)
            .body(body)
            .send()
            .await
            .unwrap();
        let (status, text) = body_text(resp).await;
        assert_eq!((status, text.as_str()), (404, ""), "{m} {suffix} while off");
    }
    assert!(find_file(off.path(), "term-push.json").is_none());

    let (on, addr) = boot(enabled_terminal(), &fake, true).await;
    for (m, suffix, body) in tp_routes() {
        let url = format!("{}/api/term-push{suffix}", base_url(addr));
        let bare = c
            .request(m.clone(), &url)
            .header("Origin", origin_header(addr));
        let resp = bare.body(body.clone()).send().await.unwrap();
        let (status, text) = body_text(resp).await;
        assert_eq!(status, 403, "{m} {suffix} without the intent");
        assert_problem(&text, "terminal-intent-required");

        let token = tp_req(&c, m.clone(), addr, &suffix)
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
        let (status, text) = body_text(token.body(body).send().await.unwrap()).await;
        assert_eq!(status, 403, "{m} {suffix} via bearer");
        assert_problem(&text, "terminal-token-refused");
    }
    assert!(find_file(on.path(), "term-push.json").is_none());
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn term_push_registers_a_browser_once_and_never_tells_its_address() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let list = || async {
        let resp = tp_req(&c, reqwest::Method::GET, addr, "")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        resp.text().await.unwrap()
    };
    let add = |endpoint: &str, finished: bool| {
        tp_req(&c, reqwest::Method::POST, addr, "")
            .body(tp_body(endpoint, finished))
            .send()
    };
    let before: serde_json::Value = serde_json::from_str(&list().await).unwrap();
    assert_eq!(before["devices"], serde_json::json!([]));
    assert_eq!(before["public_key"].as_str().unwrap().len(), 87);

    let mut ids = Vec::new();
    for finished in [false, true] {
        let (status, text) = body_text(add(TP_ENDPOINT, finished).await.unwrap()).await;
        assert_eq!(status, 200, "{text}");
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        ids.push(v["id"].as_str().unwrap().to_string());
    }
    assert_eq!(ids[0], ids[1], "the same browser");

    let text = list().await;
    let after: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(after["public_key"], before["public_key"]);
    assert_eq!(after["devices"].as_array().unwrap().len(), 1);
    assert_eq!(after["devices"][0]["name"], "Synthetic phone");
    assert_eq!(after["devices"][0]["finished"], true);
    for secret in [
        "synthetic-capability",
        "push.example.net",
        "BTBZMqHH6r4Tts7J_aSIgg",
    ] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }

    let (status, text) = body_text(add("https://127.0.0.1/x", false).await.unwrap()).await;
    assert_eq!(status, 400);
    assert_problem(&text, "bad-push-device");

    for (suffix, want) in [
        (format!("/{}", ids[0]), 204),
        (format!("/{}", ids[0]), 404),
        ("/nope".into(), 400),
    ] {
        let resp = tp_req(&c, reqwest::Method::DELETE, addr, &suffix)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), want, "{suffix}");
    }
    let resp = tp_req(&c, reqwest::Method::POST, addr, &format!("/{TP_ITEM}/test"))
        .body("{}")
        .send()
        .await
        .unwrap();
    let (status, text) = body_text(resp).await;
    assert_eq!(status, 404);
    assert_problem(&text, "push-device-not-found");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn quiet_hours_are_one_setting_for_every_device() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let put = |if_match: Option<&str>, body: &str| {
        let mut req = tp_req(&c, reqwest::Method::PUT, addr, "/quiet").body(body.to_string());
        if let Some(rev) = if_match {
            req = req.header("If-Match", rev);
        }
        req.send()
    };
    let list = || async {
        let resp = tp_req(&c, reqwest::Method::GET, addr, "")
            .send()
            .await
            .unwrap();
        resp.json::<serde_json::Value>().await.unwrap()
    };
    assert_eq!(
        list().await["quiet"],
        serde_json::json!({"rev": 0, "on": false, "from": 1380, "to": 420, "questions": false}),
        "off until somebody turns them on"
    );
    let mut stream = c
        .get(format!("{}/api/events?types=term.quiet", base_url(addr)))
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status().as_u16(), 200);

    let odd = r#"{"on":true,"from":1385,"to":420,"questions":false}"#;
    let longer = r#"{"on":true,"from":1380,"to":480,"questions":true}"#;
    for (if_match, body, want, urn) in [
        (None, TP_NIGHT, 428, "precondition-required"),
        (Some("\"0\""), odd, 400, "bad-quiet-hours"),
        (Some("\"0\""), TP_NIGHT, 200, ""),
        (Some("\"0\""), longer, 412, "quiet-hours-stale"),
        // The same again changes nothing.
        (Some("\"1\""), TP_NIGHT, 200, ""),
        (Some("\"1\""), longer, 200, ""),
    ] {
        let (status, text) = body_text(put(if_match, body).await.unwrap()).await;
        assert_eq!(status, want, "{if_match:?} {body}: {text}");
        if want != 200 {
            assert_problem(&text, urn);
        }
    }
    assert_eq!(
        list().await["quiet"],
        serde_json::json!({"rev": 2, "on": true, "from": 1380, "to": 480, "questions": true})
    );

    let mut raw = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while !(raw.contains("\"rev\":2") && raw.ends_with("\n\n")) {
        match tokio::time::timeout_at(deadline, stream.chunk()).await {
            Ok(Ok(Some(b))) => raw.push_str(&String::from_utf8_lossy(&b)),
            other => panic!("the stream ended early ({other:?}): {raw}"),
        }
    }
    let revs: Vec<serde_json::Value> = raw
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<serde_json::Value>(data.trim()).ok())
        .map(|event| event["payload"].clone())
        .filter(|payload| payload["rev"].is_number())
        .collect();
    let want = [serde_json::json!({"rev": 1}), serde_json::json!({"rev": 2})];
    assert_eq!(revs, want, "one event per change: {raw}");

    // A device says its zone, and whether it is left out of them.
    let known = tp_body(TP_ENDPOINT, false);
    let mut device: serde_json::Value = serde_json::from_str(&known).unwrap();
    device["zone"] = "Europe/Rome".into();
    device["always"] = true.into();
    let add = tp_req(&c, reqwest::Method::POST, addr, "").body(device.to_string());
    assert_eq!(add.send().await.unwrap().status().as_u16(), 200);
    assert_eq!(list().await["devices"][0]["always"], true);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

// ---------------------------------------------------------------------------
// `POST /api/tell` — one line from an agent to the operator. The CLI's route: the
// posture of a beat, not that of the terminal tier. Its limits, the duplicate and
// the quiet hours are unit-tested beside it.
// ---------------------------------------------------------------------------

/// The runner knows which session is in `TERM_ID`; the daemon was told by nobody.
fn tell_attests() -> String {
    let entries = serde_json::json!([{
        "id": TERM_ID, "pane_pid": 4242, "harness": "claude",
        "cwd": "/work/proj", "session_id": "synthetic-told",
    }]);
    ok_reply(&entries.to_string())
}

fn tell_post(
    c: &reqwest::Client,
    addr: std::net::SocketAddr,
    term: &str,
    text: &str,
) -> reqwest::RequestBuilder {
    c.post(format!("{}/api/tell", base_url(addr)))
        .json(&serde_json::json!({"term": term, "text": text}))
}

#[tokio::test]
async fn tell_takes_the_token_and_refuses_another_page_and_a_terminal_without_a_session() {
    let tmp = tempfile::tempdir().unwrap();
    let replies = [("term_sessions".to_string(), tell_attests())].into();
    let fake = spawn_fake(tmp.path(), replies);
    let c = client();
    let token = format!("Bearer {FIXTURE_TOKEN}");

    let (_on, addr) = boot(enabled_terminal(), &fake, true).await;
    // The terminal tier refuses this caller; here it is the one that is meant. The
    // daemon has just started and knows the session from the runner alone.
    let sent = tell_post(&c, addr, TERM_ID, "It is live").header("Authorization", token);
    let (status, text) = body_text(sent.send().await.unwrap()).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(text, r#"{"sent":0,"waiting":0,"missed":0}"#);
    let live = format!("{}/api/sessions/live-status", base_url(addr));
    let rows: serde_json::Value = c.get(&live).send().await.unwrap().json().await.unwrap();
    let row = &rows["sessions"][0];
    assert_eq!(row["session_id"], "synthetic-told");
    assert_eq!(row["told"]["text"], "It is live");
    assert!(row["told"]["at_unix"].as_i64().unwrap() > 1_700_000_000);

    let evil = tell_post(&c, addr, TERM_ID, "x").header("Origin", "https://evil.example");
    assert_eq!(evil.send().await.unwrap().status().as_u16(), 403);
    let other = tell_post(&c, addr, "zzzz9999", "x").send().await.unwrap();
    let (status, text) = body_text(other).await;
    assert_eq!(status, 404);
    assert_problem(&text, "tell-no-session");

    // With the terminals off there is none either.
    let (_off, addr) = boot(TerminalSection::default(), &fake, false).await;
    let resp = tell_post(&c, addr, TERM_ID, "x").send().await.unwrap();
    let (status, text) = body_text(resp).await;
    assert_eq!(status, 404);
    assert_problem(&text, "tell-no-session");
}

// ---------------------------------------------------------------------------
// `/api/groups` — the named groups of terminals. Two callers: an agent fills the
// empty place of its own terminal, once (the CLI's posture, like `tell`); making,
// moving and closing for the operator has the gate of the tier. The rules themselves
// are unit-tested beside the store.
// ---------------------------------------------------------------------------

/// `(method, path below /api/groups, body)` of each route of the operator.
fn groups_operator_routes() -> [(reqwest::Method, &'static str, &'static str); 3] {
    [
        (reqwest::Method::POST, "", r#"{"name":"Search"}"#),
        (
            reqwest::Method::POST,
            "/place",
            r#"{"term":"abcd1234","group":null}"#,
        ),
        (
            reqwest::Method::PATCH,
            "/g_0123456789ab",
            r#"{"keep":true}"#,
        ),
    ]
}

fn groups_url(addr: std::net::SocketAddr, path: &str) -> String {
    format!("{}/api/groups{path}", base_url(addr))
}

/// A press on the page: `(status, answer)`.
async fn groups_page(
    c: &reqwest::Client,
    addr: std::net::SocketAddr,
    (method, path, body): (reqwest::Method, &str, &str),
) -> (u16, serde_json::Value) {
    let req = c
        .request(method, groups_url(addr, path))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body(body.to_string());
    let (status, text) = body_text(req.send().await.unwrap()).await;
    (status, serde_json::from_str(&text).unwrap_or_default())
}

/// The command of an agent: `(status, answer)`.
async fn groups_agent(
    c: &reqwest::Client,
    addr: std::net::SocketAddr,
    path: &str,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    let req = c.post(groups_url(addr, path)).json(&body);
    let (status, text) = body_text(req.send().await.unwrap()).await;
    (status, serde_json::from_str(&text).unwrap_or_default())
}

async fn groups_of(c: &reqwest::Client, addr: std::net::SocketAddr) -> serde_json::Value {
    let url = groups_url(addr, &format!("?term={TERM_ID}"));
    c.get(url).send().await.unwrap().json().await.unwrap()
}

// invariant:4 the operator's routes of the groups are of the terminal tier
#[tokio::test]
async fn the_operators_group_routes_have_the_gate_of_the_tier() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let c = client();

    let (off, addr) = boot(TerminalSection::default(), &fake, false).await;
    for route in groups_operator_routes() {
        let (status, _) = groups_page(&c, addr, route.clone()).await;
        assert_eq!(status, 404, "{route:?}");
    }
    assert!(find_file(off.path(), "groups.json").is_none());

    let token = format!("Bearer {FIXTURE_TOKEN}");
    let evil = "https://evil.example".to_string();
    for (with_token, origin, intent, urn) in [
        (false, None, true, "terminal-origin-refused"),
        (false, Some(evil), true, ""),
        (
            false,
            Some(String::new()),
            false,
            "terminal-intent-required",
        ),
        (true, Some(String::new()), true, "terminal-token-refused"),
    ] {
        let (on, addr) = boot(enabled_terminal(), &fake, with_token).await;
        for (method, path, body) in groups_operator_routes() {
            let mut req = c
                .request(method.clone(), groups_url(addr, path))
                .header("Content-Type", "application/json")
                .body(body);
            if let Some(origin) = &origin {
                let own = origin_header(addr);
                let origin = if origin.is_empty() { &own } else { origin };
                req = req.header("Origin", origin);
            }
            if intent {
                req = req.header("x-kb-intent", "terminal");
            }
            if with_token {
                req = req.header("Authorization", &token);
            }
            let (status, text) = body_text(req.send().await.unwrap()).await;
            assert_eq!(status, 403, "{method} {path} {urn}: {text}");
            assert_problem(&text, urn);
        }
        assert!(find_file(on.path(), "groups.json").is_none());
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

// invariant:4 the manifest and the icons of a window ask for the gate of the tier
#[tokio::test]
async fn a_window_as_an_app_has_the_gate_of_the_tier_and_asks_no_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let c = client();
    let token = format!("Bearer {FIXTURE_TOKEN}");
    let get = |addr: std::net::SocketAddr, path: &str, site: Option<&str>, token: Option<&str>| {
        let mut req = c.get(format!("{}/api/windows/{path}", base_url(addr)));
        if let Some(site) = site {
            req = req.header("Sec-Fetch-Site", site);
        }
        if let Some(token) = token {
            req = req.header("Authorization", token);
        }
        req.send()
    };
    let own = Some("same-origin");

    let (_on, addr) = boot(enabled_terminal(), &fake, false).await;
    let new = (reqwest::Method::POST, "", r#"{"name":"Web shop"}"#);
    let (_, made) = groups_page(&c, addr, new).await;
    let id = made["group"]["id"].as_str().unwrap().to_string();
    let files = ["manifest.webmanifest", "icon-192.png", "icon-512.png"];

    let resp = get(addr, &format!("g/{id}/{}", files[0]), own, None);
    let resp = resp.await.unwrap();
    assert_eq!(resp.headers()["content-type"], "application/manifest+json");
    assert_eq!(resp.headers()["cache-control"], "no-store");
    let manifest: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(manifest["name"], "Web shop");
    assert_eq!(manifest["scope"], format!("/w/g/{id}/"));
    for file in &files[1..] {
        let resp = get(addr, &format!("g/{id}/{file}"), own, None);
        let resp = resp.await.unwrap();
        assert_eq!(resp.headers()["content-type"], "image/png");
        let cache = resp.headers()["cache-control"].to_str().unwrap();
        assert!(cache.starts_with("private"), "{cache}");
        let png = resp.bytes().await.unwrap();
        assert!(png.starts_with(b"\x89PNG"));
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
    // A closed one keeps its name; one that is gone has none to tell.
    let path = format!("/{id}");
    let close = (reqwest::Method::PATCH, path.as_str(), r#"{"open":false}"#);
    groups_page(&c, addr, close).await;
    // To close one asks the runner what runs in it. Nothing else here does.
    let asked = fake.conns.load(Ordering::SeqCst);
    let after = get(addr, &format!("g/{id}/{}", files[0]), own, None);
    assert_eq!(after.await.unwrap().status(), 200);
    for path in [
        "g/g_ffffffffffff/manifest.webmanifest",
        "g/nothing/manifest.webmanifest",
        "p/a%2Fb/manifest.webmanifest",
        "p/kb/icon-64.png",
        "x/kb/manifest.webmanifest",
    ] {
        let (status, text) = body_text(get(addr, path, own, None).await.unwrap()).await;
        assert_eq!((status, text.as_str()), (404, ""), "{path}");
    }

    let (_off, off) = boot(TerminalSection::default(), &fake, false).await;
    let (_tok, tok) = boot(enabled_terminal(), &fake, true).await;
    for file in files {
        let path = format!("p/kb/{file}");
        let (status, text) = body_text(get(off, &path, own, None).await.unwrap()).await;
        assert_eq!((status, text.as_str()), (404, ""), "{file}");
        for site in [None, Some("cross-site"), Some("same-site")] {
            let refused = body_text(get(addr, &path, site, None).await.unwrap()).await;
            assert_eq!(refused.0, 403, "{file} {site:?}");
            assert_problem(&refused.1, "terminal-origin-refused");
        }
        let refused = body_text(get(tok, &path, own, Some(&token)).await.unwrap()).await;
        assert_eq!(refused.0, 403, "{file}");
        assert_problem(&refused.1, "terminal-token-refused");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), asked);
}

// invariant:4 an agent's token reaches `join` and `new`, and never as the operator
#[tokio::test]
async fn an_agent_with_the_token_places_itself_and_the_list_asks_no_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let replies = [("term_sessions".to_string(), tell_attests())].into();
    let fake = spawn_fake(tmp.path(), replies);
    let c = client();
    let token = format!("Bearer {FIXTURE_TOKEN}");
    let (_on, addr) = boot(enabled_terminal(), &fake, true).await;

    let get = |origin: Option<&str>| {
        let mut req = c
            .get(groups_url(addr, "?term=abcd1234"))
            .header("Authorization", &token);
        if let Some(origin) = origin {
            req = req.header("Origin", origin);
        }
        req.send()
    };
    let (status, text) = body_text(get(None).await.unwrap()).await;
    assert_eq!(status, 200);
    assert_eq!(text, r#"{"rev":0,"groups":[],"here":{"term":"abcd1234"}}"#);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);

    let post = |path: &str, body: serde_json::Value| {
        c.post(groups_url(addr, path))
            .header("Authorization", &token)
            .json(&body)
    };
    // What the body says of who did it is no field of it.
    let forged = serde_json::json!({"term": TERM_ID, "name": "Search", "by": "you"});
    for path in ["/join", "/new"] {
        let resp = post(path, forged.clone()).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{path}");
        let evil = post(path, serde_json::json!({"term": TERM_ID, "name": "Search"}))
            .header("Origin", "https://evil.example");
        assert_eq!(evil.send().await.unwrap().status().as_u16(), 403, "{path}");
    }

    let make = serde_json::json!({
        "term": TERM_ID, "session": "synthetic-told", "name": "Reader fonts",
    });
    let (status, text) = body_text(post("/new", make).send().await.unwrap()).await;
    assert_eq!(status, 201, "{text}");
    let made: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!((&made["rev"], &made["result"]), (&1.into(), &"made".into()));
    assert_eq!(made["group"]["heading"], false);
    let by = serde_json::json!({
        "by": "command", "harness": "claude", "session": "synthetic-told",
    });
    assert_eq!(made["group"]["made_by"], by);
    let list: serde_json::Value = get(None).await.unwrap().json().await.unwrap();
    let here = &list["here"]["place"];
    assert_eq!(
        (&here["by"], &here["name"]),
        (&"command".into(), &"Reader fonts".into())
    );
}

#[tokio::test]
async fn a_group_from_an_agent_to_the_page_and_back() {
    let tmp = tempfile::tempdir().unwrap();
    let mut row: serde_json::Value = serde_json::from_str(&list_reply(&[TERM_ID])).unwrap();
    // The names of the daemon's own fields, from a runner that has some too.
    row["data"][0]["group"] = "g_ffffffffffff".into();
    row["data"][0]["group_name"] = "not ours".into();
    let replies = [
        ("term_sessions".to_string(), tell_attests()),
        ("list".to_string(), row.to_string()),
    ];
    let fake = spawn_fake(tmp.path(), replies.into());
    let (on, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let row = || async {
        let req = c.get(format!("{}/api/terms", base_url(addr)));
        let resp = req.header("x-kb-intent", "terminal").send().await.unwrap();
        let v: serde_json::Value = resp.json().await.unwrap();
        v["terms"][0].clone()
    };
    let before = row().await;
    assert!(before.get("group").is_none() && before.get("group_name").is_none());

    // The page makes one, and a near name is asked about.
    let route = (reqwest::Method::POST, "", r#"{"name":"Corpora"}"#);
    let (status, added) = groups_page(&c, addr, route.clone()).await;
    assert_eq!((status, &added["group"]["heading"]), (201, &true.into()));
    assert_eq!(groups_page(&c, addr, route).await.0, 200);
    let near = serde_json::json!({"term": TERM_ID, "name": "Corpus"});
    let (status, near) = groups_agent(&c, addr, "/new", near).await;
    assert_eq!(
        (status, &near["near"]),
        (409, &serde_json::json!(["Corpora"]))
    );
    let wrong = serde_json::json!({"term": TERM_ID, "session": "other", "name": "Corpora"});
    let (status, wrong) = groups_agent(&c, addr, "/join", wrong).await;
    assert_eq!(status, 409);
    assert_eq!(wrong["type"], "urn:kb:errors:group-not-confirmed");

    let make = serde_json::json!({"term": TERM_ID, "name": "Reader fonts"});
    let (status, made) = groups_agent(&c, addr, "/new", make).await;
    assert_eq!(status, 201, "{made}");
    let shown = row().await;
    assert_eq!(shown["group"], made["group"]["id"]);
    assert_eq!(shown["group_name"], "Reader fonts");
    assert_eq!(shown["group_by"], "command");
    assert_eq!(shown["group_harness"], "claude");
    assert_eq!(shown["group_alone"], true);
    assert_eq!(shown["project"], before["project"]);

    // It runs, so it is not closed; Undo takes the terminal out and the group away.
    let id = made["group"]["id"].as_str().unwrap();
    let path = format!("/{id}");
    let close = (reqwest::Method::PATCH, path.as_str(), r#"{"open":false}"#);
    let (status, busy) = groups_page(&c, addr, close).await;
    assert_eq!((status, &busy["busy"]), (409, &1.into()));
    let undo = r#"{"term":"abcd1234","group":null}"#;
    let (status, _) = groups_page(&c, addr, (reqwest::Method::POST, "/place", undo)).await;
    assert_eq!(status, 200);
    let list = groups_of(&c, addr).await;
    let names: Vec<&str> = list["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Corpora"]);
    let place = &list["here"]["place"];
    assert_eq!(
        (&place["group"], &place["by"]),
        (&serde_json::Value::Null, &"you".into())
    );
    let again = serde_json::json!({"term": TERM_ID, "name": "Corpora"});
    let (status, again) = groups_agent(&c, addr, "/join", again).await;
    assert_eq!(status, 409);
    assert_eq!(
        (&again["type"], &again["place"]["by"]),
        (&"urn:kb:errors:group-placed".into(), &"you".into())
    );

    // A body without `group` is no "by project".
    let half = (reqwest::Method::POST, "/place", r#"{"term":"abcd1234"}"#);
    assert_eq!(groups_page(&c, addr, half).await.0, 400);
    assert!(find_file(on.path(), "groups.json").is_some());
}

#[tokio::test]
async fn a_terminal_that_goes_on_from_a_session_starts_where_that_one_stands() {
    let tmp = tempfile::tempdir().unwrap();
    let new_term = r#"{"id":"efgh5678","harness":"claude"}"#;
    let replies = [
        ("term_sessions".to_string(), tell_attests()),
        ("list".to_string(), list_reply(&["efgh5678"])),
        ("launch".to_string(), ok_reply(new_term)),
    ];
    let fake = spawn_fake(tmp.path(), replies.into());
    let (on, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let make = serde_json::json!({"term": TERM_ID, "name": "Reader fonts"});
    let (_, made) = groups_agent(&c, addr, "/new", make).await;
    let row = || async {
        let req = c.get(format!("{}/api/terms", base_url(addr)));
        let resp = req.header("x-kb-intent", "terminal").send().await.unwrap();
        let v: serde_json::Value = resp.json().await.unwrap();
        v["terms"][0].clone()
    };
    let launch = |more: serde_json::Value| {
        let mut body = serde_json::json!({"harness": "claude", "cwd": "/work/proj"});
        let fields = more.as_object().unwrap().clone();
        body.as_object_mut().unwrap().extend(fields);
        let c = c.clone();
        async move { body_text(post_launch(&c, addr, &body.to_string()).await).await }
    };

    // A new one goes on from nobody, and its answer is the runner's own.
    let plain = launch(serde_json::json!({})).await;
    let answer = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    assert_eq!((plain.0, answer(&plain.1)), (201, answer(new_term)));
    assert!(row().await.get("group").is_none());

    let from = serde_json::json!({"handoff_from": "synthetic-told"});
    assert_eq!(launch(from.clone()).await, plain);
    let shown = row().await;
    assert_eq!(
        (&shown["group"], &shown["group_by"]),
        (&made["group"]["id"], &"inherited".into())
    );

    // The operator's choice in the launcher wins. The session was started a
    // moment ago, so another copy of it has to be asked for.
    let route = (reqwest::Method::POST, "", r#"{"name":"Search"}"#);
    let (_, search) = groups_page(&c, addr, route).await;
    let chosen = serde_json::json!({
        "group": search["group"]["id"],
        "handoff_from": "synthetic-told",
        "second_copy": true,
    });
    assert_eq!(launch(chosen.clone()).await.0, 201);
    assert_eq!(row().await["group_name"], "Search");
    let (status, _) = launch(serde_json::json!({"group": "Search"})).await;
    assert_eq!(status, 400, "a name is no id");

    // A file that cannot be written keeps no terminal from starting.
    let file = find_file(on.path(), "groups.json").unwrap();
    std::fs::write(&file, "{").unwrap();
    let (status, text) = launch(chosen).await;
    assert_eq!(status, 201);
    let answer: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (&answer["id"], &answer["group_not_saved"]),
        (&"efgh5678".into(), &true.into())
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{");
}

// invariant:4 what opens a terminal again after a restart is of the terminal tier
#[tokio::test]
async fn the_presses_after_a_restart_have_the_gate_of_the_tier() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let c = client();
    let evil = "https://evil.example";
    for (with_token, origin, intent, urn) in [
        (false, None, true, "terminal-origin-refused"),
        (false, Some(evil), true, ""),
        (false, Some(""), false, "terminal-intent-required"),
        (true, Some(""), true, "terminal-token-refused"),
    ] {
        let (on, addr) = boot(enabled_terminal(), &fake, with_token).await;
        for (method, act, body) in RESTART_PRESSES {
            let url = format!("{}/api/terms/restart/{act}", base_url(addr));
            let mut req = c.request(method.parse().unwrap(), url).body(*body);
            if let Some(origin) = origin {
                let own = origin_header(addr);
                req = req.header("Origin", if origin.is_empty() { &own } else { origin });
            }
            if intent {
                req = req.header("x-kb-intent", "terminal");
            }
            if with_token {
                req = req.header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
            }
            let (status, text) = body_text(req.send().await.unwrap()).await;
            assert_eq!(status, 403, "{act} {urn}: {text}");
            assert_problem(&text, urn);
        }
        assert!(find_file(on.path(), "term-restart.json").is_none());
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

/// `(method, last part of the path, body)`.
const RESTART_PRESSES: &[(&str, &str, &str)] = &[
    ("POST", "reopen", "{}"),
    ("POST", "go-on", "{}"),
    ("POST", "done", ""),
    ("PUT", "auto", "{\"on\":true}"),
];

// ---------------------------------------------------------------------------
// `/api/terms/order` — the operator's own order of the terminals. The rules are
// unit-tested beside the store.
// ---------------------------------------------------------------------------

/// A press on the page: `(status, answer)`.
async fn order_page(
    c: &reqwest::Client,
    addr: std::net::SocketAddr,
    path: &str,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    let req = c
        .post(format!("{}/api/terms/order{path}", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .json(&body);
    let (status, text) = body_text(req.send().await.unwrap()).await;
    (status, serde_json::from_str(&text).unwrap_or_default())
}

fn order_move() -> serde_json::Value {
    let row = |term: &str| serde_json::json!({"term": term, "block": "project:proj"});
    serde_json::json!({
        "term": "bbbb2222",
        "before": "aaaa1111",
        "rows": [row("aaaa1111"), row("bbbb2222")],
    })
}

/// The whole project `proj` goes above another one.
fn block_move() -> serde_json::Value {
    serde_json::json!({
        "block": "project:proj",
        "before": "project:other",
        "blocks": ["project:other", "project:proj"],
    })
}

// invariant:4 the operator's own order of the terminals is of the terminal tier
#[tokio::test]
async fn the_order_routes_have_the_gate_of_the_tier() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let c = client();
    let token = format!("Bearer {FIXTURE_TOKEN}");
    let evil = "https://evil.example".to_string();
    for (with_token, origin, intent, urn) in [
        (false, None, true, "terminal-origin-refused"),
        (false, Some(evil), true, ""),
        (
            false,
            Some(String::new()),
            false,
            "terminal-intent-required",
        ),
        (true, Some(String::new()), true, "terminal-token-refused"),
    ] {
        let (on, addr) = boot(enabled_terminal(), &fake, with_token).await;
        let clear = serde_json::json!({"blocks": ["project:proj"]});
        let by_name = serde_json::json!({"blocks": [], "by_name": true});
        for (path, body) in [
            ("", order_move()),
            ("", block_move()),
            ("/automatic", clear),
            ("/automatic", by_name),
        ] {
            let url = format!("{}/api/terms/order{path}", base_url(addr));
            let mut req = c.post(url).json(&body);
            if let Some(origin) = &origin {
                let own = origin_header(addr);
                let origin = if origin.is_empty() { &own } else { origin };
                req = req.header("Origin", origin);
            }
            if intent {
                req = req.header("x-kb-intent", "terminal");
            }
            if with_token {
                req = req.header("Authorization", &token);
            }
            let (status, text) = body_text(req.send().await.unwrap()).await;
            assert_eq!(status, 403, "{path} {urn}: {text}");
            assert_problem(&text, urn);
        }
        assert!(find_file(on.path(), "term-order.json").is_none());
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_moved_terminal_keeps_its_place_when_its_session_starts_again() {
    let tmp = tempfile::tempdir().unwrap();
    let list = |ids: [&str; 2]| {
        let mut v: serde_json::Value = serde_json::from_str(&list_reply(&ids)).unwrap();
        v["data"][1]["resume_sid"] = "synthetic-b".into();
        // The names of the daemon's own fields, from a runner that has some too.
        v["data"][0]["order_at"] = 77.into();
        v["data"][0]["order_fixed"] = true.into();
        v.to_string()
    };
    let launched = r#"{"id":"cccc3333","harness":"omp"}"#;
    let replies = [
        ("list".to_string(), list(["aaaa1111", "bbbb2222"])),
        ("launch".to_string(), ok_reply(launched)),
    ];
    let fake = spawn_fake(tmp.path(), replies.into());
    let (on, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let rows = || async {
        let req = c.get(format!("{}/api/terms", base_url(addr)));
        let resp = req.header("x-kb-intent", "terminal").send().await.unwrap();
        let v: serde_json::Value = resp.json().await.unwrap();
        v["terms"].as_array().unwrap().clone()
    };
    let before = rows().await;
    assert_eq!(before[0]["order_fixed"], false);
    assert!(before[0].get("order_at").is_none());

    let (status, answer) = order_page(&c, addr, "", order_move()).await;
    assert_eq!(status, 200, "{answer}");
    assert!(answer["rev"].as_u64().unwrap() >= 1);
    let now = rows().await;
    assert_eq!(now[0]["order_fixed"], true);
    let at = |row: &serde_json::Value| row["order_at"].as_u64().unwrap();
    assert!(at(&now[1]) < at(&now[0]), "{now:?}");

    // It is started again: a new terminal, in the same place. The runner's list
    // has it a moment later, and the first one is over by then.
    let body = serde_json::json!({
        "harness": "omp", "cwd": "/work/proj",
        "resume_sid": "synthetic-b", "second_copy": true,
    });
    let (status, text) = body_text(post_launch(&c, addr, &body.to_string()).await).await;
    assert_eq!(status, 201, "{text}");
    let file = find_file(on.path(), "term-order.json").unwrap();
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let chains: Vec<u64> = doc["chains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_u64().unwrap())
        .collect();
    let of = |term: &str| doc["terms"][term]["chain"].as_u64().unwrap();
    // The first one still runs here, so the second stands directly after it.
    assert_eq!(chains, [of("bbbb2222"), of("cccc3333"), of("aaaa1111")]);

    // One that names no session says which terminal it is started in place of.
    let fresh = r#"{"harness":"omp","cwd":"/work/proj","place_of":"aaaa1111"}"#;
    assert_eq!(post_launch(&c, addr, fresh).await.status(), 201);
    let bad = r#"{"harness":"omp","cwd":"/work/proj","place_of":"/w"}"#;
    assert_eq!(post_launch(&c, addr, bad).await.status(), 400);
    let sent = fake.reqs.lock().unwrap().clone();
    assert!(sent.iter().all(|req| req.get("place_of").is_none()));

    // A body that names no row, or a path, is not read.
    for bad in [
        serde_json::json!({"term": "a1", "before": "b1", "rows": []}),
        serde_json::json!({"term": "a1", "before": "b1", "after": "b1", "rows": [
            {"term": "a1", "block": "project:p"}, {"term": "b1", "block": "project:p"},
        ]}),
        serde_json::json!({"term": "a1", "before": "b1", "rows": [
            {"term": "a1", "block": "project:/w/p"}, {"term": "b1", "block": "project:p"},
        ]}),
    ] {
        assert_eq!(order_page(&c, addr, "", bad.clone()).await.0, 400, "{bad}");
    }

    let clear = serde_json::json!({"blocks": ["project:proj"]});
    assert_eq!(order_page(&c, addr, "/automatic", clear).await.0, 200);
    assert_eq!(rows().await[0]["order_fixed"], false);

    // A whole project is moved by the same route. Its rows say where it stands.
    assert!(rows().await[0].get("order_block").is_none());
    let (status, answer) = order_page(&c, addr, "", block_move()).await;
    assert_eq!(status, 200, "{answer}");
    let row = &rows().await[0];
    assert_eq!(row["order_block"], 0);
    assert_eq!(row["order_fixed"], false);
    let mut path = block_move();
    path["blocks"][0] = "project:/w/other".into();
    path["before"] = "project:/w/other".into();
    let both = serde_json::json!({
        "term": "aaaa1111", "block": "project:proj", "before": "project:other",
        "blocks": ["project:other", "project:proj"],
    });
    for bad in [path, both] {
        assert_eq!(order_page(&c, addr, "", bad.clone()).await.0, 400, "{bad}");
    }
    let nothing = serde_json::json!({"blocks": []});
    assert_eq!(order_page(&c, addr, "/automatic", nothing).await.0, 400);
    let by_name = serde_json::json!({"blocks": [], "by_name": true});
    assert_eq!(order_page(&c, addr, "/automatic", by_name).await.0, 200);
    assert!(rows().await[0].get("order_block").is_none());

    // A file that cannot be read is left as it is, and the list goes on without it.
    std::fs::write(&file, "{").unwrap();
    let (status, answer) = order_page(&c, addr, "", order_move()).await;
    assert_eq!(status, 500);
    assert_eq!(answer["type"], "urn:kb:errors:term-order-corrupt");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{");
    let row = &rows().await[0];
    assert!(row.get("order_fixed").is_none() && row.get("order_at").is_none());
}

// ---------------------------------------------------------------------------
// kbt2 CMDSTORE — `/api/terms/commands`, the daemon-owned command-catalogue
// overlay. Same gate as every terminal route; the fake runner is only here so
// `boot` has a socket, and no catalogue route may ever dial it.
// ---------------------------------------------------------------------------

const CM_DEFAULTS: &str = include_str!("../../../web/src/terminal/commands/defaults.json");
const CM_SENTINEL: &str = "synthetic-catalogue-sentinel-9c2f";

fn cm_url(addr: std::net::SocketAddr) -> String {
    format!("{}/api/terms/commands", base_url(addr))
}

/// A browser-shaped mutation: own Origin + intent + JSON.
fn cm_req(
    c: &reqwest::Client,
    method: reqwest::Method,
    addr: std::net::SocketAddr,
) -> reqwest::RequestBuilder {
    c.request(method, cm_url(addr))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
}

/// A browser-shaped same-origin GET: intent only, no Origin.
fn cm_get(c: &reqwest::Client, addr: std::net::SocketAddr) -> reqwest::RequestBuilder {
    c.get(cm_url(addr)).header("x-kb-intent", "terminal")
}

fn cm_put(
    c: &reqwest::Client,
    addr: std::net::SocketAddr,
    if_match: &str,
    body: &str,
) -> reqwest::RequestBuilder {
    cm_req(c, reqwest::Method::PUT, addr)
        .header("If-Match", if_match)
        .body(body.to_string())
}

fn cm_file(tmp: &tempfile::TempDir) -> Option<std::path::PathBuf> {
    find_file(tmp.path(), "term-commands.json")
}

fn cm_routes() -> Vec<(reqwest::Method, Option<&'static str>)> {
    vec![
        (reqwest::Method::GET, None),
        (
            reqwest::Method::PUT,
            Some("{\"hidden\":{\"claude\":[\"help\"]}}"),
        ),
        (reqwest::Method::DELETE, None),
    ]
}

fn cm_etag(resp: &reqwest::Response) -> Option<String> {
    resp.headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(String::from)
}

fn cm_no_store(resp: &reqwest::Response) -> bool {
    resp.headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        == Some("no-store")
}

fn cm_item_ids(v: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    for (h, hv) in v["harnesses"].as_object().unwrap() {
        for g in hv["groups"].as_array().unwrap() {
            for it in g["items"].as_array().unwrap() {
                out.push(format!("{h}/{}", it["id"].as_str().unwrap()));
            }
        }
    }
    out
}

#[tokio::test]
async fn disabled_by_default_returns_bodiless_404_on_every_term_commands_route() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(TerminalSection::default(), &fake, false).await;
    let c = client();
    for (m, body) in cm_routes() {
        let mut req = cm_req(&c, m.clone(), addr).header("If-Match", "\"0\"");
        if let Some(b) = body {
            req = req.body(b.to_string());
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 404, "{m}");
        assert!(resp.headers().get("content-type").is_none(), "{m}");
        assert!(cm_no_store(&resp), "{m}");
        let (_s, text) = body_text(resp).await;
        assert!(text.is_empty(), "{m} must be bodiless, got {text}");
    }
    // A disabled tier answers 404 even with no intent and no Origin, and
    // even for an oversize body.
    let resp = c.get(cm_url(addr)).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    let resp = cm_put(&c, addr, "\"0\"", &" ".repeat(70_000))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
    assert!(cm_file(&tmp).is_none(), "a disabled tier writes nothing");
}

#[tokio::test]
async fn every_term_commands_route_enforces_intent_and_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    for (m, body) in cm_routes() {
        let build = |origin: Option<&str>, intent: Option<&str>| {
            let mut req = c
                .request(m.clone(), cm_url(addr))
                .header("Content-Type", "application/json")
                .header("If-Match", "\"0\"");
            if let Some(o) = origin {
                req = req.header("Origin", o);
            }
            if let Some(i) = intent {
                req = req.header("x-kb-intent", i);
            }
            if let Some(b) = body {
                req = req.body(b.to_string());
            }
            req
        };
        let own = origin_header(addr);
        for intent in [None, Some("nope")] {
            let resp = build(Some(&own), intent).send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 403, "{m} intent {intent:?}");
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "terminal-intent-required");
        }
        for origin in ["http://x.artifacts.localhost", "https://evil.example"] {
            let resp = build(Some(origin), Some("terminal")).send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 403, "{m} origin {origin}");
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "origin-refused");
        }
        let resp = build(None, Some("terminal")).send().await.unwrap();
        if m == reqwest::Method::GET {
            assert_eq!(
                resp.status().as_u16(),
                200,
                "GET without Origin is admitted"
            );
        } else {
            assert_eq!(resp.status().as_u16(), 403, "{m} without Origin");
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "terminal-origin-refused");
        }
    }
    let resp = cm_get(&c, addr)
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
    assert!(
        cm_file(&tmp).is_none(),
        "a refused request must write nothing"
    );
}

#[tokio::test]
async fn term_commands_refuse_token_callers_and_loopback_without_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let c = client();
    for (m, body) in cm_routes() {
        let mut req = cm_req(&c, m.clone(), addr)
            .header("If-Match", "\"0\"")
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
        if let Some(b) = body {
            req = req.body(b.to_string());
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{m} via bearer");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-token-refused");
        let mut req = c.request(m.clone(), cm_url(addr));
        if let Some(b) = body {
            req = req
                .header("Content-Type", "application/json")
                .body(b.to_string());
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{m} bare loopback");
    }
    assert!(cm_file(&tmp).is_none());
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn term_commands_fresh_get_is_the_defaults_at_rev_zero() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let resp = cm_get(&c, addr).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(cm_etag(&resp).as_deref(), Some("\"0\""));
    assert!(cm_no_store(&resp));
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["rev"], 0);
    let defaults: serde_json::Value = serde_json::from_str(CM_DEFAULTS).unwrap();
    let mut want = Vec::new();
    for (h, hv) in defaults["harnesses"].as_object().unwrap() {
        for g in hv["groups"].as_array().unwrap() {
            for it in g["items"].as_array().unwrap() {
                want.push(format!("{h}/{}", it["id"].as_str().unwrap()));
            }
        }
    }
    assert_eq!(cm_item_ids(&v), want, "the shipped item ids, in order");
    for (_, hv) in v["harnesses"].as_object().unwrap() {
        for g in hv["groups"].as_array().unwrap() {
            assert_eq!(g["origin"], "default");
            for it in g["items"].as_array().unwrap() {
                assert_eq!(it["origin"], "default");
            }
        }
    }
    assert!(cm_file(&tmp).is_none(), "a GET must not create the file");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn term_commands_if_match_flow_validation_and_reset_over_http() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let edit = serde_json::json!({
        "harnesses": {"claude": {"groups": [{"id": "slash", "label": "Slash commands", "items": [
            {"id": "help", "kind": "command", "label": CM_SENTINEL, "text": "/help", "mode": "paste"},
            {"id": "reply-new", "kind": "reply", "label": "Mine", "text": "go on"}
        ]}]}}
    })
    .to_string();

    // PUT without If-Match: 428, nothing written.
    let resp = cm_req(&c, reqwest::Method::PUT, addr)
        .body(edit.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 428);
    assert!(cm_no_store(&resp));
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "precondition-required");
    assert!(cm_file(&tmp).is_none());
    // A malformed If-Match: 400.
    let resp = cm_put(&c, addr, "banana", &edit).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 400);

    // The current rev: 200, rev 1, `help` is now an overlay entry.
    let resp = cm_put(&c, addr, "\"0\"", &edit).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(cm_etag(&resp).as_deref(), Some("\"1\""));
    assert!(cm_no_store(&resp));
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["rev"], 1);
    let slash = v["harnesses"]["claude"]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "slash")
        .unwrap();
    let help = slash["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == "help")
        .unwrap();
    assert_eq!(help["origin"], "overlay");
    assert_eq!(help["label"], CM_SENTINEL);
    let compact = slash["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == "compact")
        .unwrap();
    assert_eq!(compact["origin"], "default");
    let file = cm_file(&tmp).expect("overlay file");
    let after_put = std::fs::read(&file).unwrap();
    assert!(!file.with_extension("json.tmp").exists());

    // The same rev again: 412 naming the current rev, file byte-identical.
    let resp = cm_put(&c, addr, "\"0\"", &edit).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 412);
    assert_eq!(cm_etag(&resp).as_deref(), Some("\"1\""));
    let text = resp.text().await.unwrap();
    assert_problem(&text, "commands-stale");
    let body: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(body["rev"], 1, "a typed rev in the 412 body");
    assert!(
        !text.contains(CM_SENTINEL),
        "a problem must not echo content"
    );
    assert_eq!(std::fs::read(&file).unwrap(), after_put);
    // A stale DELETE: 412, nothing removed.
    let resp = cm_req(&c, reqwest::Method::DELETE, addr)
        .header("If-Match", "\"0\"")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 412);
    assert_eq!(std::fs::read(&file).unwrap(), after_put);

    // An identical overlay with the current rev is a no-op: rev stays 1.
    let resp = cm_put(&c, addr, "\"1\"", &edit).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(cm_etag(&resp).as_deref(), Some("\"1\""));
    assert_eq!(std::fs::read(&file).unwrap(), after_put);

    // An invalid item: 400 `bad-catalogue` with the ordered defect list.
    let bad = serde_json::json!({"harnesses": {"claude": {"groups": [
        {"id": "g", "label": "G", "items": [
            {"id": "x", "kind": "command", "label": "X", "text": "a\nb", "mode": "run"}]}]}}})
    .to_string();
    let resp = cm_put(&c, addr, "\"1\"", &bad).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "bad-catalogue");
    let body: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(body["errors"][0]["code"], "run-multiline");
    assert_eq!(
        body["errors"][0]["path"],
        "/harnesses/claude/groups/0/items/0/text"
    );
    // Not JSON, an unknown top-level key, a bad hidden id.
    let resp = cm_put(&c, addr, "\"1\"", "not json").send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    let resp = cm_put(&c, addr, "\"1\"", "{\"rev\":9}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    let resp = cm_put(&c, addr, "\"1\"", "{\"hidden\":{\"claude\":[\"BAD ID\"]}}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    // A merge that breaks the item cap: 409, not a stored overlay.
    let items: Vec<serde_json::Value> = (0..200)
        .map(|i| serde_json::json!({"id": format!("n{i}"), "kind": "reply", "label": "n", "text": "n"}))
        .collect();
    let big = serde_json::json!({"harnesses": {"claude": {"groups": [
        {"id": "big", "label": "Big", "items": items}]}}})
    .to_string();
    let resp = cm_put(&c, addr, "\"1\"", &big).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "catalogue-too-large");
    assert_eq!(
        std::fs::read(&file).unwrap(),
        after_put,
        "every refusal leaves the file"
    );

    // DELETE: defaults only, and the rev keeps climbing (never back to 0).
    let resp = cm_req(&c, reqwest::Method::DELETE, addr)
        .header("If-Match", "\"1\"")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(cm_etag(&resp).as_deref(), Some("\"2\""));
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["rev"], 2);
    for (_, hv) in v["harnesses"].as_object().unwrap() {
        for g in hv["groups"].as_array().unwrap() {
            assert_eq!(g["origin"], "default");
            for it in g["items"].as_array().unwrap() {
                assert_eq!(it["origin"], "default");
            }
        }
    }
    let after_reset = std::fs::read(&file).unwrap();
    // A second DELETE is a no-op: rev stays 2, bytes unchanged.
    let resp = cm_req(&c, reqwest::Method::DELETE, addr)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(cm_etag(&resp).as_deref(), Some("\"2\""));
    assert_eq!(std::fs::read(&file).unwrap(), after_reset);
    // A GET agrees.
    let resp = cm_get(&c, addr).send().await.unwrap();
    assert_eq!(cm_etag(&resp).as_deref(), Some("\"2\""));
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        0,
        "never dials the runner"
    );
}

#[tokio::test]
async fn term_commands_body_cap_is_exactly_64_kib() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let pad = |n: usize| format!("{{}}{}", " ".repeat(n - 2));
    let resp = cm_put(&c, addr, "\"0\"", &pad(65_536))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "exactly the cap is accepted");
    let resp = cm_put(&c, addr, "\"0\"", &pad(65_537))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 413);
    assert!(cm_no_store(&resp));
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "payload-too-large");
    assert!(
        cm_file(&tmp).is_none(),
        "an empty overlay and a 413 write nothing"
    );
}

#[tokio::test]
async fn term_commands_corrupt_file_is_a_typed_500_and_left_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    // Land a real file first, then corrupt it in place.
    let resp = cm_put(&c, addr, "\"0\"", "{\"hidden\":{\"claude\":[\"help\"]}}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let file = cm_file(&tmp).unwrap();
    std::fs::write(&file, b"{\"schema\":\"kb-term-commands/9\",\"rev\":3}").unwrap();
    let before = std::fs::read(&file).unwrap();
    let resp = cm_get(&c, addr).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 500);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "commands-corrupt");
    let resp = cm_put(&c, addr, "\"3\"", "{\"hidden\":{\"claude\":[\"compact\"]}}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 500);
    let resp = cm_req(&c, reqwest::Method::DELETE, addr)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 500);
    assert_eq!(std::fs::read(&file).unwrap(), before, "never reset");
}

/// 20 writers, each carrying the rev it read: exactly one wins a round, the
/// other 19 get 412, the final rev counts the winners and the file is valid.
#[tokio::test]
async fn twenty_concurrent_term_commands_puts_exactly_one_wins_per_round() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let mut wins = 0u64;
    for round in 0..3u64 {
        let rev = cm_get(&c, addr)
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap()["rev"]
            .as_u64()
            .unwrap();
        assert_eq!(rev, wins);
        let mut tasks = Vec::new();
        for i in 0..20 {
            let c = c.clone();
            tasks.push(tokio::spawn(async move {
                let body = serde_json::json!({"hidden": {"claude": [format!("r{round}w{i}")]}})
                    .to_string();
                cm_put(&c, addr, &format!("\"{rev}\""), &body)
                    .send()
                    .await
                    .unwrap()
                    .status()
                    .as_u16()
            }));
        }
        let mut ok = 0;
        let mut stale = 0;
        for t in tasks {
            match t.await.unwrap() {
                200 => ok += 1,
                412 => stale += 1,
                other => panic!("unexpected status {other}"),
            }
        }
        assert_eq!((ok, stale), (1, 19), "round {round}");
        wins += 1;
    }
    let v: serde_json::Value = cm_get(&c, addr).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["rev"], wins);
    let doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(cm_file(&tmp).unwrap()).unwrap()).unwrap();
    assert_eq!(doc["schema"], "kb-term-commands/1");
    assert_eq!(doc["rev"], wins);
}

/// One SSE frame per durable change, `{rev}` only and no catalogue text; a
/// 412, a 400, a no-op PUT and a no-op DELETE emit nothing.
#[tokio::test]
async fn term_commands_emit_exactly_one_content_free_event_per_durable_change() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let mut stream = c
        .get(format!("{}/api/events?types=term.commands", base_url(addr)))
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status().as_u16(), 200);
    let collector = tokio::spawn(async move {
        let mut raw = String::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(3000);
        loop {
            let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remain.is_zero() {
                break;
            }
            match tokio::time::timeout(remain, stream.chunk()).await {
                Ok(Ok(Some(b))) => raw.push_str(&String::from_utf8_lossy(&b)),
                _ => break,
            }
        }
        raw
    });

    let edit = serde_json::json!({"harnesses": {"omp": {"groups": [
        {"id": "mine", "label": CM_SENTINEL, "items": [
            {"id": "m1", "kind": "reply", "label": CM_SENTINEL, "text": CM_SENTINEL}]}]}}})
    .to_string();
    let ok = cm_put(&c, addr, "\"0\"", &edit).send().await.unwrap(); // rev 1
    assert_eq!(ok.status().as_u16(), 200);
    let stale = cm_put(&c, addr, "\"0\"", &edit).send().await.unwrap(); // 412
    assert_eq!(stale.status().as_u16(), 412);
    let noop = cm_put(&c, addr, "\"1\"", &edit).send().await.unwrap(); // no-op
    assert_eq!(noop.status().as_u16(), 200);
    let bad = cm_put(&c, addr, "\"1\"", "{\"rev\":1}")
        .send()
        .await
        .unwrap(); // 400
    assert_eq!(bad.status().as_u16(), 400);
    let del = cm_req(&c, reqwest::Method::DELETE, addr)
        .send()
        .await
        .unwrap(); // rev 2
    assert_eq!(del.status().as_u16(), 200);
    let noop_del = cm_req(&c, reqwest::Method::DELETE, addr)
        .send()
        .await
        .unwrap();
    assert_eq!(noop_del.status().as_u16(), 200);

    let raw = collector.await.unwrap();
    assert!(
        !raw.contains(CM_SENTINEL),
        "catalogue text must never ride an event: {raw}"
    );
    let mut seen = Vec::new();
    for frame in raw.split("\n\n") {
        let mut event = "";
        let mut data = "";
        for line in frame.lines() {
            if let Some(v) = line.strip_prefix("event:") {
                event = v.trim();
            } else if let Some(v) = line.strip_prefix("data:") {
                data = v.trim();
            }
        }
        if event != "term.commands" {
            continue;
        }
        let body: serde_json::Value = serde_json::from_str(data).unwrap();
        let payload = body["payload"].as_object().expect("payload object");
        let keys: Vec<&str> = payload.keys().map(|k| k.as_str()).collect();
        assert_eq!(keys, ["rev"]);
        seen.push(payload["rev"].as_u64().unwrap());
    }
    assert_eq!(
        seen,
        vec![1, 2],
        "exactly one event per durable change: {raw}"
    );
}

// ---------------------------------------------------------------- FXUP
// `POST /api/terms/{id}/files` runs the same handler gate as every other
// terminal POST, before any id, query, size or length handling.

fn files_url(addr: std::net::SocketAddr, id: &str) -> String {
    format!("{}/api/terms/{id}/files?name=a.pdf", base_url(addr))
}

#[tokio::test]
async fn files_route_disabled_is_a_bodiless_404_even_for_an_oversize_length() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(TerminalSection::default(), &fake, false).await;
    for len in [64usize, 33 * 1024 * 1024] {
        let resp = client()
            .post(files_url(addr, TERM_ID))
            .header("Origin", origin_header(addr))
            .header("x-kb-intent", "terminal")
            .header("Content-Length", len.to_string())
            .body(vec![0u8; 64])
            .send()
            .await;
        // An oversize declared length with a short body may be cut by the
        // client; only the answered case carries assertions.
        if let Ok(resp) = resp {
            assert_eq!(resp.status().as_u16(), 404, "len {len}");
            assert!(resp.headers().get("content-type").is_none());
            let (_s, text) = body_text(resp).await;
            assert!(text.is_empty(), "bodiless, got: {text}");
        }
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn files_route_gate_matrix_refuses_before_the_runner_is_dialled() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let c = client();
    let url = files_url(addr, TERM_ID);

    // No Origin (loopback does not bypass), with and without intent.
    let resp = c
        .post(&url)
        .header("x-kb-intent", "terminal")
        .body(vec![1u8; 16])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-origin-refused");

    // A wrong Origin: refused (daemon allowlist or terminal gate, both end
    // in `origin-refused`).
    let resp = c
        .post(&url)
        .header("Origin", "https://evil.example")
        .header("x-kb-intent", "terminal")
        .body(vec![1u8; 16])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "origin-refused");

    // Missing and wrong intent.
    for intent in [None, Some("nope")] {
        let mut req = c
            .post(&url)
            .header("Origin", origin_header(addr))
            .body(vec![1u8; 16]);
        if let Some(v) = intent {
            req = req.header("x-kb-intent", v);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "intent {intent:?}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-intent-required");
    }

    // A token caller is refused by default.
    let resp = c
        .post(&url)
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .body(vec![1u8; 16])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-token-refused");

    // The gate runs before the id check: a refused caller never learns
    // whether the id was valid.
    let resp = c
        .post(files_url(addr, "BAD_ID"))
        .header("x-kb-intent", "terminal")
        .body(vec![1u8; 16])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);

    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        0,
        "a refused request must never dial the runner"
    );
}

// ---------------------------------------------------------------- FXSAVE
// `POST /api/terms/{id}/files/keep` runs the same handler gate as every other
// terminal POST, before any id, body or configuration handling. (The blob
// read `GET .../kept/{artifact_id}` is in `every_get_suffix` above.)

fn keep_url(addr: std::net::SocketAddr, id: &str) -> String {
    format!("{}/api/terms/{id}/files/keep", base_url(addr))
}

const KEEP_BODY: &str = r#"{"path":"a.txt"}"#;

#[tokio::test]
async fn keep_route_disabled_is_a_bodiless_404() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(TerminalSection::default(), &fake, false).await;
    let resp = client()
        .post(keep_url(addr, TERM_ID))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("content-type", "application/json")
        .body(KEEP_BODY)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    assert!(resp.headers().get("content-type").is_none());
    let (_s, text) = body_text(resp).await;
    assert!(text.is_empty(), "bodiless, got: {text}");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn keep_route_gate_matrix_refuses_before_the_runner_is_dialled() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let c = client();
    let url = keep_url(addr, TERM_ID);
    let post = |u: &str| {
        c.post(u.to_string())
            .header("content-type", "application/json")
            .body(KEEP_BODY)
    };

    // No Origin (loopback does not bypass).
    let resp = post(&url)
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-origin-refused");

    // A wrong Origin.
    let resp = post(&url)
        .header("Origin", "https://evil.example")
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "origin-refused");

    // Missing and wrong intent.
    for intent in [None, Some("nope")] {
        let mut req = post(&url).header("Origin", origin_header(addr));
        if let Some(v) = intent {
            req = req.header("x-kb-intent", v);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "intent {intent:?}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-intent-required");
    }

    // A token caller is refused by default.
    let resp = post(&url)
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-token-refused");

    // The gate runs before the id and body checks: a refused caller never
    // learns whether the id or the body was valid.
    let resp = c
        .post(keep_url(addr, "BAD_ID"))
        .header("x-kb-intent", "terminal")
        .body("not json")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);

    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        0,
        "a refused request must never dial the runner"
    );
}

/// `DELETE /api/terms/{id}/files/{name}` (FILEDELETE): the same gate, before
/// the id and the name are looked at.
#[tokio::test]
async fn file_delete_gate_matrix_refuses_before_the_runner_is_dialled() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let own = origin_header(addr);
    let url = |id: &str, name: &str| format!("{}/api/terms/{id}/files/{name}", base_url(addr));
    let good = url(TERM_ID, "0123456789ab-a.md");
    let bearer = format!("Bearer {FIXTURE_TOKEN}");
    let intent = ("x-kb-intent", "terminal");
    let rows = [
        // Loopback does not bypass.
        (good.as_str(), vec![intent], "terminal-origin-refused"),
        (
            good.as_str(),
            vec![intent, ("Origin", "https://evil.example")],
            "origin-refused",
        ),
        (
            good.as_str(),
            vec![("Origin", own.as_str())],
            "terminal-intent-required",
        ),
        (
            good.as_str(),
            vec![("Origin", own.as_str()), ("x-kb-intent", "nope")],
            "terminal-intent-required",
        ),
        (
            good.as_str(),
            vec![
                ("Origin", own.as_str()),
                intent,
                ("Authorization", bearer.as_str()),
            ],
            "terminal-token-refused",
        ),
    ];
    for (url, headers, urn) in rows {
        let mut req = client().delete(url);
        for (name, value) in &headers {
            req = req.header(*name, *value);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{headers:?}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, urn);
    }
    // Refused by the gate, so it is not told that the id is wrong.
    let resp = client()
        .delete(url("BAD_ID", "x"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    // Admitted, and refused for what it names.
    for (id, name) in [
        ("BAD_ID", "0123456789ab-a.md"),
        (TERM_ID, ".tmp-up-a"),
        (TERM_ID, "a%2Fb"),
        (TERM_ID, "..%2Fx"),
        (TERM_ID, "a%20b"),
    ] {
        let resp = client()
            .delete(url(id, name))
            .header("Origin", own.clone())
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{id} {name}");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

// ---------------------------------------------------------------------
// kbt2 CHGDIFF: `GET /api/terms/{id}/diff?path=`. A self-contained block
// (the shared GET tables above are not edited): the gate rows, the request
// validation (the runner is never dialled for a bad one), the relay, and
// the old-runner mapping.
// ---------------------------------------------------------------------

fn diff_url(addr: std::net::SocketAddr, query: &str) -> String {
    format!("{}/api/terms/{TERM_ID}/diff{query}", base_url(addr))
}

// SEARCH — `POST /api/terms/search`. The gate rows of the route are in the
// tables above; these are its own rules.

/// POST as the web app sends it: the page's own Origin and the intent.
async fn post_search(addr: std::net::SocketAddr, body: String) -> reqwest::Response {
    client()
        .post(format!("{}/api/terms/search", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap()
}

fn search_body(text: &str) -> String {
    serde_json::json!({ "text": text }).to_string()
}

const FOUND: &str = r#"{"terms":[{"id":"abcd1234","hits":[{"text":"a <b>needle</b>","from_end":3}],"more":true}],"searched":4,"skipped":1}"#;

#[tokio::test]
async fn search_route_refuses_token_callers_and_bad_texts_before_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let resp = client()
        .post(format!("{}/api/terms/search", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .body(search_body("needle"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    assert_problem(&body_text(resp).await.1, "terminal-token-refused");

    const SENTINEL: &str = "synthetic-search-sentinel";
    let long = format!("{SENTINEL}{}", "x".repeat(200));
    for (body, status) in [
        (String::new(), 400),
        ("{}".to_string(), 400),
        (format!("{{\"text\":\"{SENTINEL}\",\"regex\":true}}"), 400),
        (search_body("a"), 400),
        (search_body("  a  "), 400),
        (search_body(&format!("{SENTINEL}\n")), 400),
        (search_body(&long), 400),
        (search_body(&SENTINEL.repeat(400)), 413),
    ] {
        let resp = post_search(addr, body).await;
        assert_eq!(resp.status().as_u16(), status);
        let (_s, text) = body_text(resp).await;
        assert!(!text.contains(SENTINEL), "a refusal repeats the text");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn search_route_relays_the_text_and_the_runners_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let replies = [("search".to_string(), ok_reply(FOUND))].into();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let resp = post_search(addr, search_body(" Needle.* ")).await;
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(resp.headers()["cache-control"], "no-store");
    assert_eq!(resp.text().await.unwrap(), FOUND);
    assert_eq!(
        *fake.reqs.lock().unwrap(),
        [serde_json::json!({"op": "search", "text": " Needle.* "})]
    );
}

#[tokio::test]
async fn search_route_names_an_older_runner_and_keeps_other_refusals() {
    let too_old = "bad request: unknown variant `search`, expected one of `list`, `launch`";
    let other = "bad request: unknown variant `zzz`, expected one of `list`, `search`";
    for (reply, status, urn) in [
        (
            err_reply("bad-request", too_old),
            409,
            "urn:kb:errors:terminal-runner-too-old",
        ),
        (
            err_reply("bad-request", other),
            400,
            "urn:kb:errors:bad-request",
        ),
        (
            ok_reply("{\"terms\":7}"),
            502,
            "urn:kb:errors:terminal-bad-reply",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), [("search".to_string(), reply.clone())].into());
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let resp = post_search(addr, search_body("needle")).await;
        assert_eq!(resp.status().as_u16(), status, "{reply}");
        let problem: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(problem["type"], urn, "{reply}");
    }
}

/// While one search runs a second is refused at once, and never reaches the
/// runner; when the first is done the next one runs.
#[tokio::test]
async fn search_route_runs_one_search_at_a_time() {
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    // The runner answers each search when the test lets it.
    let go = Arc::new(tokio::sync::Semaphore::new(0));
    let (count, gate) = (conns.clone(), go.clone());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            let mut reader = tokio::io::BufReader::new(stream);
            let mut line = String::new();
            let _ = reader.read_line(&mut line).await;
            gate.acquire().await.unwrap().forget();
            let reply = format!("{}\n", ok_reply(FOUND));
            let _ = reader.get_mut().write_all(reply.as_bytes()).await;
        }
    });
    let fake = FakeRunner {
        conns,
        reqs: Arc::default(),
        socket,
    };
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let first = tokio::spawn(post_search(addr, search_body("needle")));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while fake.conns.load(Ordering::SeqCst) == 0 {
        assert!(tokio::time::Instant::now() < deadline, "no first search");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let second = post_search(addr, search_body("other")).await;
    assert_eq!(second.status().as_u16(), 409);
    assert_problem(&body_text(second).await.1, "terminal-conflict");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 1);
    go.add_permits(2);
    assert_eq!(first.await.unwrap().status().as_u16(), 200);
    let third = post_search(addr, search_body("other")).await;
    assert_eq!(third.status().as_u16(), 200);
}

fn err_reply(code: &str, message: &str) -> String {
    format!("{{\"status\":\"err\",\"code\":\"{code}\",\"message\":\"{message}\"}}")
}

// The queue of heavy jobs — `GET /api/terms/turns` and `POST
// /api/terms/turns/{id}`. Their gate rows are in the tables above; these are the
// relay, what is refused before it, and an older runner.

const QUEUE: &str = r#"{"turns":[{"id":"q1w2e3r4t5","name":"cargo test","folder":"demo","term_id":"abcd1234","state":"running","since_unix":1700000000,"stopping":false}]}"#;

/// POST as the web app sends it.
async fn post_turn(addr: std::net::SocketAddr, id: &str, body: &str) -> reqwest::Response {
    client()
        .post(format!("{}/api/terms/turns/{id}", base_url(addr)))
        .header("Origin", origin_header(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap()
}

async fn get_turns(addr: std::net::SocketAddr) -> reqwest::Response {
    client()
        .get(format!("{}/api/terms/turns", base_url(addr)))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn the_queue_of_heavy_jobs_is_relayed_and_changed_by_job_id() {
    let tmp = tempfile::tempdir().unwrap();
    let replies = [
        ("turns".to_string(), ok_reply(QUEUE)),
        ("turn_act".to_string(), ok_reply("{\"turns\":[]}")),
    ]
    .into();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let resp = get_turns(addr).await;
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(resp.headers()["cache-control"], "no-store");
    assert_eq!(resp.text().await.unwrap(), QUEUE);
    let resp = post_turn(addr, "q1w2e3r4t5", "{\"act\":\"first\"}").await;
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(resp.text().await.unwrap(), "{\"turns\":[]}");
    let asked = fake.reqs.lock().unwrap().clone();
    let want = [
        serde_json::json!({"op": "turns"}),
        serde_json::json!({"op": "turn_act", "id": "q1w2e3r4t5", "act": "first"}),
    ];
    assert_eq!(asked, want);
    // What is wrong in itself never reaches the runner.
    let long = format!("{{\"act\":\"stop\"{}}}", " ".repeat(1024));
    for (id, body, status) in [
        ("NOT-AN-ID", "{\"act\":\"stop\"}", 400),
        ("q1w2e3r4t5", "{\"act\":\"last\"}", 400),
        ("q1w2e3r4t5", "{}", 400),
        ("q1w2e3r4t5", "{\"act\":\"stop\",\"all\":true}", 400),
        ("q1w2e3r4t5", long.as_str(), 413),
    ] {
        let resp = post_turn(addr, id, body).await;
        assert_eq!(resp.status().as_u16(), status, "{id} {status}");
    }
    assert_eq!(fake.reqs.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn the_queue_names_an_older_runner_and_a_job_that_is_over() {
    let too_old = "bad request: unknown variant `turns`, expected one of `list`, `launch`";
    let tmp = tempfile::tempdir().unwrap();
    let replies = [
        ("turns".to_string(), err_reply("bad-request", too_old)),
        (
            "turn_act".to_string(),
            err_reply("not-found", "this job is over"),
        ),
    ]
    .into();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let resp = get_turns(addr).await;
    assert_eq!(resp.status().as_u16(), 409);
    assert_problem(&body_text(resp).await.1, "terminal-runner-too-old");
    let resp = post_turn(addr, "q1w2e3r4t5", "{\"act\":\"stop\"}").await;
    assert_eq!(resp.status().as_u16(), 404);
    assert_problem(&body_text(resp).await.1, "this job is over");
}

// `GET /api/usage-limits` — how much of each plan on the host is used. The
// merge of its two sources is unit-tested beside it; these are the gate and
// the whole way from the runner and the beat to the browser.

fn usage_url(addr: std::net::SocketAddr) -> String {
    format!("{}/api/usage-limits", base_url(addr))
}

/// The answer to the web app's own request.
async fn usage_limits(addr: std::net::SocketAddr) -> serde_json::Value {
    let resp = client()
        .get(usage_url(addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(resp.headers()["cache-control"], "no-store");
    resp.json().await.unwrap()
}

#[tokio::test]
async fn usage_limits_are_terminal_tier_and_a_refused_read_never_dials_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_off, addr) = boot(TerminalSection::default(), &fake, false).await;
    let resp = client().get(usage_url(addr)).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    assert!(body_text(resp).await.1.is_empty());

    let (_on, addr) = boot(enabled_terminal(), &fake, true).await;
    let token = format!("Bearer {FIXTURE_TOKEN}");
    let intent = ("x-kb-intent", "terminal");
    for (headers, urn) in [
        (vec![], "terminal-intent-required"),
        (
            vec![intent, ("Origin", "https://evil.example")],
            "terminal-origin-refused",
        ),
        (
            vec![intent, ("sec-fetch-site", "cross-site")],
            "terminal-origin-refused",
        ),
        (
            vec![intent, ("Authorization", token.as_str())],
            "terminal-token-refused",
        ),
    ] {
        let mut req = client().get(usage_url(addr));
        for (name, value) in headers {
            req = req.header(name, value);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{urn}");
        assert_problem(&body_text(resp).await.1, urn);
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn usage_limits_join_the_runner_and_claudes_status_line() {
    let now = chrono::Utc::now().timestamp();
    let host = serde_json::json!({
        "state": "ok", "checked_unix": now - 60, "providers": [
            {"provider": "openai-codex", "account": null, "fetched_unix": now - 60, "limits": [
                {"window": "7d", "label": "7 days", "shared": true, "used_pct": 100,
                 "resets_unix": now + 3600, "status": "exhausted"},
            ]},
            {"provider": "anthropic", "account": null, "fetched_unix": now - 60, "limits": [
                {"window": "5h", "label": "Claude 5 Hour", "shared": true, "used_pct": 10,
                 "resets_unix": now + 3600, "status": "ok"},
            ]},
        ],
    });
    let tmp = tempfile::tempdir().unwrap();
    let replies = [("usage_limits".to_string(), ok_reply(&host.to_string()))].into();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    // Another harness's figures are not Claude's; a session kb has never seen
    // still tells the truth about the plan.
    for (harness, pct) in [("claude", 12), ("codex", 77)] {
        let beat = serde_json::json!({
            "v": 1, "session_id": "synthetic", "harness": harness, "event": "status",
            "at": now.to_string(),
            "status": {"rate_limits": {"five_hour": {"used_pct": pct, "resets_at": now + 3600}}},
        });
        let resp = client()
            .post(format!("{}/api/sessions/beat", base_url(addr)))
            .json(&beat)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
    }
    let got = usage_limits(addr).await;
    assert_eq!(got["reason"], serde_json::Value::Null);
    assert_eq!(got["plans"][0]["windows"][0]["status"], "exhausted");
    let claude = &got["plans"][1]["windows"][0];
    assert_eq!(claude["used_pct"], 12);
    assert_eq!(claude["source"], "claude-code");
    assert_eq!(
        *fake.reqs.lock().unwrap(),
        [serde_json::json!({"op": "usage_limits"})],
        "nothing of the request reaches the runner"
    );
}

#[tokio::test]
async fn usage_limits_without_a_reading_are_an_answer_with_a_reason() {
    let too_old = "bad request: unknown variant `usage_limits`, expected one of `list`, `launch`";
    for (reply, reason) in [
        (err_reply("bad-request", too_old), "runner-too-old"),
        (err_reply("internal", "synthetic"), "failed"),
        (ok_reply("7"), "unreadable"),
        (
            ok_reply(r#"{"state":"not-installed","checked_unix":null,"providers":[]}"#),
            "not-installed",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), [("usage_limits".to_string(), reply)].into());
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let want = serde_json::json!({"checked_at": null, "reason": reason, "plans": []});
        assert_eq!(usage_limits(addr).await, want);
    }
}

// `GET /api/usage-by-session` — whose tokens the last hours were. The figures
// are unit-tested beside it; these are the gate and the shape of an empty answer.

#[tokio::test]
async fn usage_by_session_is_terminal_tier_and_the_gate_answers_first() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_off, addr) = boot(TerminalSection::default(), &fake, false).await;
    let resp = client()
        .get(format!("{}/api/usage-by-session?window=5h", base_url(addr)))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    assert!(body_text(resp).await.1.is_empty());

    let (_on, addr) = boot(enabled_terminal(), &fake, true).await;
    // A query that is wrong too is refused by the gate, not by the query.
    let url = format!("{}/api/usage-by-session?window=1y", base_url(addr));
    let token = format!("Bearer {FIXTURE_TOKEN}");
    let intent = ("x-kb-intent", "terminal");
    for (headers, status, urn) in [
        (vec![], 403, "terminal-intent-required"),
        (
            vec![intent, ("Origin", "https://evil.example")],
            403,
            "terminal-origin-refused",
        ),
        (
            vec![intent, ("Authorization", token.as_str())],
            403,
            "terminal-token-refused",
        ),
        (vec![intent], 400, "urn:kb:errors:bad-request"),
    ] {
        let mut req = client().get(&url);
        for (name, value) in headers {
            req = req.header(name, value);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), status, "{urn}");
        assert_problem(&body_text(resp).await.1, urn);
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn usage_by_session_without_a_session_is_an_empty_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let resp = client()
        .get(format!(
            "{}/api/usage-by-session?window=7d&provider=anthropic",
            base_url(addr)
        ))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(resp.headers()["cache-control"], "no-store");
    let got: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(got["window"], "7d");
    assert_eq!(got["provider"], "anthropic");
    assert_eq!(got["tokens"]["total"], 0);
    assert_eq!(got["sessions"], serde_json::json!([]));
    assert_eq!(got["not_covered"]["waiting"], 0);
}

#[tokio::test]
async fn diff_route_is_a_bodiless_404_when_the_tier_is_off() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(TerminalSection::default(), &fake, false).await;
    for with_intent in [false, true] {
        let mut req = client().get(diff_url(addr, "?path=a.txt"));
        if with_intent {
            req = req.header("x-kb-intent", "terminal");
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 404);
        assert!(resp.headers().get("content-type").is_none());
        let (_s, text) = body_text(resp).await;
        assert!(text.is_empty(), "must be bodiless, got: {text}");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn diff_route_gate_refusals_never_dial_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, true).await;
    let c = client();
    let own = origin_header(addr);
    let url = diff_url(addr, "?path=a.txt");

    // No intent, with and without an Origin (loopback gets no bypass).
    for origin in [None, Some(own.clone())] {
        let mut req = c.get(&url);
        if let Some(o) = origin {
            req = req.header("Origin", o);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403);
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-intent-required");
    }
    // Cross-site and same-site fetch metadata, even from the own Origin.
    for site in ["cross-site", "same-site"] {
        for origin in [None, Some(own.clone())] {
            let mut req = c
                .get(&url)
                .header("x-kb-intent", "terminal")
                .header("sec-fetch-site", site);
            if let Some(o) = origin {
                req = req.header("Origin", o);
            }
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 403, "site {site}");
            let (_s, text) = body_text(resp).await;
            assert_problem(&text, "terminal-origin-refused");
        }
    }
    // A present wrong Origin.
    for origin in ["http://x.artifacts.localhost", "https://evil.example"] {
        let resp = c
            .get(&url)
            .header("x-kb-intent", "terminal")
            .header("Origin", origin)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "origin {origin}");
        let (_s, text) = body_text(resp).await;
        assert_problem(&text, "terminal-origin-refused");
    }
    // A token caller.
    let resp = c
        .get(&url)
        .header("x-kb-intent", "terminal")
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    let (_s, text) = body_text(resp).await;
    assert_problem(&text, "terminal-token-refused");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn diff_route_validates_the_request_before_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let c = client();
    let long = format!("?path={}", "a".repeat(4097));
    let bad: Vec<(String, String)> = vec![
        (
            format!("{}/api/terms/BAD_ID/diff?path=a.txt", base_url(addr)),
            "bad id".to_string(),
        ),
        (diff_url(addr, ""), "missing path".to_string()),
        (diff_url(addr, "?path="), "empty path".to_string()),
        (diff_url(addr, "?path=a%00b"), "NUL".to_string()),
        (diff_url(addr, &long), "oversize".to_string()),
        (
            diff_url(addr, "?path=a.txt&root=up"),
            "root is not a parameter".to_string(),
        ),
        (
            diff_url(addr, "?path=a.txt&x=1"),
            "unknown param".to_string(),
        ),
    ];
    for (url, what) in bad {
        let resp = c
            .get(&url)
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{what}");
    }
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        0,
        "a malformed request must never dial the runner"
    );
}

#[tokio::test]
async fn diff_route_relays_the_runner_answer_with_no_store() {
    let mut replies = std::collections::HashMap::new();
    replies.insert(
        "fs_diff".to_string(),
        ok_reply("{\"state\":\"diff\",\"diff\":\"-a\\n+b\\n\",\"bytes\":6,\"truncated\":false}"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let resp = client()
        .get(diff_url(addr, "?path=src%2Fa.txt"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .unwrap()
            .to_str()
            .unwrap(),
        "no-store"
    );
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["state"], "diff");
    assert_eq!(v["diff"], "-a\n+b\n");
    assert_eq!(v["bytes"], 6);
    assert_eq!(v["truncated"], false);
    let reqs = fake.reqs.lock().unwrap().clone();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0]["op"], "fs_diff");
    assert_eq!(reqs[0]["id"], TERM_ID);
    assert_eq!(reqs[0]["path"], "src/a.txt");
    assert!(reqs[0].get("root").is_none(), "the diff has no root");
}

#[tokio::test]
async fn diff_route_maps_runner_errors_and_the_old_runner() {
    // (runner reply, expected status, expected body state)
    let old = err_reply(
        "bad-request",
        "bad request: unknown variant `fs_diff`, expected one of `list`, `launch`",
    );
    let other_bad = err_reply("bad-request", "bad request: path contains a NUL byte");
    let other_variant = err_reply(
        "bad-request",
        "bad request: unknown variant `zzz`, expected",
    );
    let cases: Vec<(String, u16, Option<&str>)> = vec![
        (old, 200, Some("runner-too-old")),
        (other_bad, 400, None),
        (other_variant, 400, None),
        (
            err_reply("outside-root", "path is outside the root"),
            403,
            None,
        ),
        (err_reply("not-a-file", "not a regular file"), 422, None),
        (err_reply("not-found", "no such session"), 404, None),
    ];
    for (reply, status, state) in cases {
        let mut replies = std::collections::HashMap::new();
        replies.insert("fs_diff".to_string(), reply.clone());
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), replies);
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let resp = client()
            .get(diff_url(addr, "?path=a.txt"))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), status, "{reply}");
        assert_eq!(
            resp.headers()
                .get("cache-control")
                .unwrap()
                .to_str()
                .unwrap(),
            "no-store"
        );
        if let Some(want) = state {
            let v: serde_json::Value = resp.json().await.unwrap();
            assert_eq!(v["state"], want);
            assert_eq!(v["bytes"], 0);
            assert_eq!(v["truncated"], false);
            assert!(v.get("diff").is_none());
        }
    }
}

// ---------------------------------------------------------------------
// `GET /api/terms/{id}/changes?base=` and the diff's `base`: the request
// validation, the relay and the old-runner mapping. The gate rows are in
// the shared GET table.
// ---------------------------------------------------------------------

fn changes_url(addr: std::net::SocketAddr, query: &str) -> String {
    format!("{}/api/terms/{TERM_ID}/changes{query}", base_url(addr))
}

async fn get_terminal(url: &str) -> reqwest::Response {
    client()
        .get(url)
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn changes_route_validates_the_request_before_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), Default::default());
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    for url in [
        format!("{}/api/terms/BAD_ID/changes", base_url(addr)),
        changes_url(addr, "?base=HEAD~3"),
        changes_url(addr, "?base="),
        changes_url(addr, "?path=a.txt"),
        changes_url(addr, "?copy=/w/other"),
        diff_url(addr, "?path=a.txt&copy=.."),
        format!("{}/api/terms/BAD_ID/copies", base_url(addr)),
        diff_url(addr, "?path=a.txt&base=main"),
    ] {
        assert_eq!(get_terminal(&url).await.status().as_u16(), 400, "{url}");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn changes_route_relays_the_list_and_the_base() {
    const LIST: &str = r#"{"state":"listed","base_label":"main","files":[{"path":"a.txt","status":"modified","added":1,"removed":null,"binary":false,"stamp":"s"}],"more":2,"unnamed":1,"truncated":true}"#;
    let mut replies = std::collections::HashMap::new();
    replies.insert("fs_changes".to_string(), ok_reply(LIST));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    for (query, base) in [
        ("", "head"),
        ("?base=head", "head"),
        ("?base=branch", "branch"),
    ] {
        let resp = get_terminal(&changes_url(addr, query)).await;
        assert_eq!(resp.status().as_u16(), 200, "{query}");
        assert_eq!(resp.headers()["cache-control"], "no-store");
        let got: serde_json::Value = resp.json().await.unwrap();
        let want: serde_json::Value = serde_json::from_str(LIST).unwrap();
        assert_eq!(got, want);
        let sent = fake.reqs.lock().unwrap().clone();
        let sent = sent.iter().rfind(|r| r["op"] == "fs_changes").unwrap();
        assert_eq!(sent["id"], TERM_ID);
        assert_eq!(sent["base"], base);
    }
}

#[tokio::test]
async fn an_older_runner_is_named_for_the_list_and_for_a_diff_with_a_base() {
    let no_list = "bad request: unknown variant `fs_changes`, expected one of `list`";
    let no_base = "bad request: unknown field `base`, expected `id` or `path`";
    let mut replies = std::collections::HashMap::new();
    replies.insert("fs_changes".to_string(), err_reply("bad-request", no_list));
    replies.insert("fs_diff".to_string(), err_reply("bad-request", no_base));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    for url in [
        changes_url(addr, "?base=branch"),
        diff_url(addr, "?path=a.txt&base=head"),
    ] {
        let resp = get_terminal(&url).await;
        assert_eq!(resp.status().as_u16(), 200, "{url}");
        let v: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(v["state"], "runner-too-old", "{url}");
    }
    // A diff that named no base is not the older runner's fault.
    let resp = get_terminal(&diff_url(addr, "?path=a.txt")).await;
    assert_eq!(resp.status().as_u16(), 400);
}

/// The id of a copy goes to the runner as it came, and without one the request
/// is the one an older runner knows.
#[tokio::test]
async fn a_copy_is_asked_for_by_its_id() {
    const LIST: &str = r#"{"state":"listed","base_label":null,"files":[],"more":0,"unnamed":0,"truncated":false,"place":{"folder":"/w/copies/login-page","name":"login-page","main":false,"branch":"fix/login","commits":3,"default_branch":false,"compare_with":"origin/main"}}"#;
    const DIFF: &str = r#"{"state":"clean","bytes":0,"truncated":false}"#;
    const COPIES: &str = r#"{"state":"listed","copies":[{"id":"0123456789abcdef","name":"login-page","folder":"/w/copies/login-page","main":false,"own":false,"branch":null,"committed_at":null}],"more":0}"#;
    const ID: &str = "0123456789abcdef";
    let mut replies = std::collections::HashMap::new();
    replies.insert("fs_changes".to_string(), ok_reply(LIST));
    replies.insert("fs_diff".to_string(), ok_reply(DIFF));
    replies.insert("fs_copies".to_string(), ok_reply(COPIES));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    let copies = format!("{}/api/terms/{TERM_ID}/copies", base_url(addr));
    for (url, op, want, copy) in [
        (copies, "fs_copies", COPIES, None),
        (changes_url(addr, ""), "fs_changes", LIST, None),
        (
            changes_url(addr, &format!("?copy={ID}")),
            "fs_changes",
            LIST,
            Some(ID),
        ),
        (
            diff_url(addr, &format!("?path=a.txt&copy={ID}")),
            "fs_diff",
            DIFF,
            Some(ID),
        ),
    ] {
        let resp = get_terminal(&url).await;
        assert_eq!(resp.status().as_u16(), 200, "{url}");
        assert_eq!(resp.headers()["cache-control"], "no-store");
        let got: serde_json::Value = resp.json().await.unwrap();
        let want: serde_json::Value = serde_json::from_str(want).unwrap();
        assert_eq!(got, want, "{url}");
        let sent = fake.reqs.lock().unwrap().clone();
        let sent = sent.iter().rfind(|r| r["op"] == op).unwrap();
        assert_eq!(sent.get("copy").and_then(|c| c.as_str()), copy, "{url}");
    }
}

#[tokio::test]
async fn an_older_runner_is_named_for_a_copy() {
    let no_copies = "bad request: unknown variant `fs_copies`, expected one of `list`";
    let no_copy = "bad request: unknown field `copy`, expected `id` or `base`";
    let mut replies = std::collections::HashMap::new();
    replies.insert("fs_copies".to_string(), err_reply("bad-request", no_copies));
    replies.insert("fs_changes".to_string(), err_reply("bad-request", no_copy));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
    for url in [
        format!("{}/api/terms/{TERM_ID}/copies", base_url(addr)),
        changes_url(addr, "?copy=0123456789abcdef"),
    ] {
        let resp = get_terminal(&url).await;
        assert_eq!(resp.status().as_u16(), 200, "{url}");
        let v: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(v["state"], "runner-too-old", "{url}");
    }
}

#[tokio::test]
async fn changes_route_keeps_the_runners_refusals() {
    for (code, want) in [("not-found", 404), ("bad-request", 400)] {
        let mut replies = std::collections::HashMap::new();
        replies.insert("fs_changes".to_string(), err_reply(code, "no"));
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), replies);
        let (_tmp, addr) = boot(enabled_terminal(), &fake, false).await;
        let resp = get_terminal(&changes_url(addr, "")).await;
        assert_eq!(resp.status().as_u16(), want, "{code}");
    }
}
