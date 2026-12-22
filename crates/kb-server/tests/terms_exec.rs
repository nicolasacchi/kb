//! `POST /api/terms/{id}/exec` (EXEC) over the REAL router with a FAKE
//! scripted unix runner.
//!
//! The fake counts connections and records every request line, so "the
//! runner was never dialed" and "the runner received exactly the contract
//! JSON" are observable assertions. Every payload is synthetic.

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

/// The runner's `exec` data for a command that printed `hi` and exited 0.
const EXITED: &str = r#"{"state":"exited","exit_code":0,"signal":null,"output":"hi\n","truncated":false,"duration_ms":12}"#;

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

/// One scripted reply line for every request, a connection counter and the
/// parsed request lines.
struct Fake {
    conns: Arc<AtomicUsize>,
    reqs: Arc<Mutex<Vec<serde_json::Value>>>,
    reply: Arc<Mutex<String>>,
    socket: std::path::PathBuf,
}

impl Fake {
    fn dials(&self) -> usize {
        self.conns.load(Ordering::SeqCst)
    }

    fn requests(&self) -> Vec<serde_json::Value> {
        self.reqs.lock().unwrap().clone()
    }

    fn set_reply(&self, line: &str) {
        *self.reply.lock().unwrap() = line.to_string();
    }
}

fn ok_reply(data: &str) -> String {
    format!("{{\"status\":\"ok\",\"data\":{data}}}")
}

fn err_reply(code: &str, message: &str) -> String {
    serde_json::json!({"status": "err", "code": code, "message": message}).to_string()
}

/// A runner that answers every request with the current scripted line
/// (the `exited` reply until a test sets another).
fn spawn_fake(dir: &std::path::Path) -> Fake {
    let sock = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let reqs: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let reply = Arc::new(Mutex::new(ok_reply(EXITED)));
    let (counter, sink, script) = (conns.clone(), reqs.clone(), reply.clone());
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => return,
            };
            counter.fetch_add(1, Ordering::SeqCst);
            let sink = sink.clone();
            let script = script.clone();
            tokio::spawn(async move {
                let mut line = String::new();
                let mut reader = tokio::io::BufReader::new(stream);
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let parsed: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                sink.lock().unwrap().push(parsed);
                let reply = script.lock().unwrap().clone();
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    Fake {
        conns,
        reqs,
        reply,
        socket: sock,
    }
}

async fn boot(
    terminal: TerminalSection,
    fake: &Fake,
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

/// The tier on, exec left at its default (off).
fn tier_only() -> TerminalSection {
    TerminalSection {
        enabled: Some(true),
        ..Default::default()
    }
}

/// The tier on and `[terminal] exec = true`.
fn exec_on() -> TerminalSection {
    TerminalSection {
        enabled: Some(true),
        exec: Some(true),
        ..Default::default()
    }
}

fn exec_url(addr: std::net::SocketAddr, id: &str) -> String {
    format!("http://{addr}/api/terms/{id}/exec")
}

fn origin(addr: std::net::SocketAddr) -> String {
    format!("http://{addr}")
}

fn body(command: &str, shell: &str) -> String {
    serde_json::json!({"command": command, "shell": shell}).to_string()
}

/// An admitted operator request: own Origin, the intent header, a JSON body.
async fn post_exec(addr: std::net::SocketAddr, id: &str, body: String) -> reqwest::Response {
    reqwest::Client::new()
        .post(exec_url(addr, id))
        .header("Origin", origin(addr))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap()
}

fn no_store(resp: &reqwest::Response) -> bool {
    resp.headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        == Some("no-store")
}

async fn problem(resp: reqwest::Response) -> serde_json::Value {
    assert_eq!(
        resp.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/problem+json")
    );
    resp.json().await.unwrap()
}

#[tokio::test]
async fn exec_is_off_by_default_a_typed_404_and_the_runner_is_never_dialed() {
    for terminal in [
        tier_only(),
        TerminalSection {
            exec: Some(false),
            ..tier_only()
        },
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path());
        let (_tmp, addr) = boot(terminal, &fake, false).await;
        let resp = post_exec(addr, TERM_ID, body("ls", "sh")).await;
        assert_eq!(resp.status().as_u16(), 404);
        assert!(no_store(&resp));
        let v = problem(resp).await;
        assert_eq!(v["type"], "urn:kb:errors:terminal-exec-disabled");
        assert_eq!(v["status"], 404);
        // Off wins over every later check: a bad id or a bad body is still
        // the disabled answer.
        let resp = post_exec(addr, "BAD_ID", "not json".to_string()).await;
        assert_eq!(resp.status().as_u16(), 404);
        assert_eq!(
            problem(resp).await["type"],
            "urn:kb:errors:terminal-exec-disabled"
        );
        assert_eq!(fake.dials(), 0, "exec off must never dial the runner");
    }
}

#[tokio::test]
async fn a_disabled_tier_is_the_bodiless_404_even_with_exec_on() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let terminal = TerminalSection {
        exec: Some(true),
        ..Default::default()
    };
    let (_tmp, addr) = boot(terminal, &fake, false).await;
    let resp = post_exec(addr, TERM_ID, body("ls", "sh")).await;
    assert_eq!(resp.status().as_u16(), 404);
    assert!(resp.headers().get("content-type").is_none());
    assert!(no_store(&resp));
    assert!(resp.text().await.unwrap().is_empty());
    assert_eq!(fake.dials(), 0);
}

/// A refused caller gets the gate's answer whether exec is on or off, so
/// the route says nothing about the switch to a caller the gate refuses.
#[tokio::test]
async fn the_gate_runs_before_the_exec_switch() {
    for terminal in [tier_only(), exec_on()] {
        let on = terminal.exec();
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path());
        let (_tmp, addr) = boot(terminal, &fake, true).await;
        let c = reqwest::Client::new();
        let own = origin(addr);

        // No intent header, or the wrong one.
        for intent in [None, Some("nope")] {
            let mut req = c
                .post(exec_url(addr, TERM_ID))
                .header("Origin", own.clone())
                .header("Content-Type", "application/json")
                .body(body("ls", "sh"));
            if let Some(v) = intent {
                req = req.header("x-kb-intent", v);
            }
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 403, "exec {on} intent {intent:?}");
            assert_eq!(
                problem(resp).await["type"],
                "urn:kb:errors:terminal-intent-required"
            );
        }
        // No Origin (loopback gets no bypass) is the gate's own refusal. A
        // foreign one is refused by the daemon-wide origin allowlist before
        // the handler runs.
        for (bad_origin, urn) in [
            (None, "urn:kb:errors:terminal-origin-refused"),
            (Some("https://evil.example"), "urn:kb:errors:origin-refused"),
        ] {
            let mut req = c
                .post(exec_url(addr, TERM_ID))
                .header("x-kb-intent", "terminal")
                .header("Content-Type", "application/json")
                .body(body("ls", "sh"));
            if let Some(o) = bad_origin {
                req = req.header("Origin", o);
            }
            let resp = req.send().await.unwrap();
            assert_eq!(
                resp.status().as_u16(),
                403,
                "exec {on} origin {bad_origin:?}"
            );
            assert_eq!(problem(resp).await["type"], urn);
        }
        // A token caller.
        let resp = c
            .post(exec_url(addr, TERM_ID))
            .header("Origin", own.clone())
            .header("x-kb-intent", "terminal")
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
            .header("Content-Type", "application/json")
            .body(body("ls", "sh"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403, "exec {on} token caller");
        assert_eq!(
            problem(resp).await["type"],
            "urn:kb:errors:terminal-token-refused"
        );
        assert_eq!(
            fake.dials(),
            0,
            "a refused request must never dial the runner"
        );
    }
}

#[tokio::test]
async fn bad_requests_are_refused_before_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let (_tmp, addr) = boot(exec_on(), &fake, false).await;

    let resp = post_exec(addr, "BAD_ID", body("ls", "sh")).await;
    assert_eq!(resp.status().as_u16(), 400, "bad terminal id");

    let json = |v: serde_json::Value| v.to_string();
    let bad: Vec<(String, &str)> = vec![
        (body("", "sh"), "empty command"),
        (body("   \t ", "sh"), "blank command"),
        (body(&"a".repeat(2001), "sh"), "command over 2000 bytes"),
        (body("ls\nrm -rf x", "sh"), "newline"),
        (body("ls\r", "sh"), "carriage return"),
        (body("a\u{0}b", "sh"), "NUL"),
        (body("a\u{7}b", "sh"), "bell"),
        (body("a\u{1b}[31mb", "sh"), "escape"),
        (body("a\u{7f}b", "sh"), "delete"),
        (body("ls\u{2028}rm", "sh"), "line separator"),
        (body("ls\u{2029}rm", "sh"), "paragraph separator"),
        (body("a\u{200e}b", "sh"), "left-to-right mark"),
        (body("a\u{200f}b", "sh"), "right-to-left mark"),
        (body("a\u{202a}b", "sh"), "embedding, first"),
        (body("a\u{202e}b", "sh"), "override, last"),
        (body("a\u{2066}b", "sh"), "isolate, first"),
        (body("a\u{2069}b", "sh"), "isolate, last"),
        (body("a\u{061c}b", "sh"), "Arabic letter mark"),
        (body("a\u{200b}b", "sh"), "zero-width space"),
        (body("a\u{200d}b", "sh"), "zero-width joiner"),
        (body("a\u{2060}b", "sh"), "word joiner"),
        (body("\u{feff}ls", "sh"), "byte order mark"),
        (body("a\u{e0000}b", "sh"), "tag block, first"),
        (body("a\u{e007f}b", "sh"), "tag block, last"),
        (body("ls", "fish"), "unknown shell"),
        (body("ls", "SH"), "shell is case-sensitive"),
        (body("ls", ""), "empty shell"),
        (json(serde_json::json!({"command": "ls"})), "missing shell"),
        (json(serde_json::json!({"shell": "sh"})), "missing command"),
        (
            json(serde_json::json!({"command": "ls", "shell": 1})),
            "shell is not a string",
        ),
        (
            json(serde_json::json!({"command": ["ls"], "shell": "sh"})),
            "command is not a string",
        ),
        (
            json(serde_json::json!({"command": "ls", "shell": "sh", "cwd": "/"})),
            "unknown field",
        ),
        (
            json(serde_json::json!({"command": "ls", "shell": "sh", "timeout_secs": -1})),
            "negative timeout",
        ),
        (
            json(serde_json::json!({"command": "ls", "shell": "sh", "timeout_secs": "30"})),
            "timeout is not a number",
        ),
        ("not json".to_string(), "not JSON"),
        (String::new(), "empty body"),
    ];
    for (payload, what) in bad {
        let resp = post_exec(addr, TERM_ID, payload).await;
        assert_eq!(resp.status().as_u16(), 400, "{what}");
        assert!(no_store(&resp), "{what}");
        let v = problem(resp).await;
        assert_eq!(v["type"], "urn:kb:errors:bad-request", "{what}");
    }

    // Over the 8 KiB body cap: refused by size, before the body is parsed.
    let big = serde_json::json!({"command": "ls", "shell": "sh", "pad": "x".repeat(8200)});
    let resp = post_exec(addr, TERM_ID, big.to_string()).await;
    assert_eq!(resp.status().as_u16(), 413);
    assert_eq!(
        problem(resp).await["type"],
        "urn:kb:errors:payload-too-large"
    );

    assert_eq!(
        fake.dials(),
        0,
        "a malformed request must never dial the runner"
    );
}

/// The caps are exact: a 2000-byte command and an 8192-byte body pass, one
/// byte more of body does not.
#[tokio::test]
async fn the_command_and_body_caps_are_exact() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let (_tmp, addr) = boot(exec_on(), &fake, false).await;

    let resp = post_exec(addr, TERM_ID, body(&"a".repeat(2000), "sh")).await;
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(fake.dials(), 1);

    // JSON allows trailing whitespace, so padding sets the body size alone.
    let mut at_cap = body("ls", "sh");
    at_cap.push_str(&" ".repeat(8 * 1024 - at_cap.len()));
    assert_eq!(at_cap.len(), 8 * 1024);
    let mut over = at_cap.clone();
    over.push(' ');
    let resp = post_exec(addr, TERM_ID, at_cap).await;
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(fake.dials(), 2);
    let resp = post_exec(addr, TERM_ID, over).await;
    assert_eq!(resp.status().as_u16(), 413);
    assert_eq!(fake.dials(), 2);
}

#[tokio::test]
async fn an_admitted_request_reaches_the_runner_as_the_contract_json() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let (_tmp, addr) = boot(exec_on(), &fake, false).await;

    let with_timeout =
        serde_json::json!({"command": "make test", "shell": "bash", "timeout_secs": 60});
    let resp = post_exec(addr, TERM_ID, with_timeout.to_string()).await;
    assert_eq!(resp.status().as_u16(), 200);
    assert!(no_store(&resp));
    assert_eq!(
        resp.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(
        v,
        serde_json::from_str::<serde_json::Value>(EXITED).unwrap()
    );

    // No timeout named: the key is absent, so the runner applies its default.
    // A tab is the one control character a command may carry.
    let resp = post_exec(addr, TERM_ID, body("printf 'a\tb'", "zsh")).await;
    assert_eq!(resp.status().as_u16(), 200);

    let reqs = fake.requests();
    assert_eq!(
        reqs.len(),
        2,
        "one runner call per exec: no viewer is opened and no typing is reported"
    );
    assert_eq!(
        reqs[0],
        serde_json::json!({
            "op": "exec",
            "id": TERM_ID,
            "command": "make test",
            "shell": "bash",
            "timeout_secs": 60
        })
    );
    assert_eq!(
        reqs[1],
        serde_json::json!({
            "op": "exec",
            "id": TERM_ID,
            "command": "printf 'a\tb'",
            "shell": "zsh"
        })
    );
}

/// Every expected outcome is a 200 carrying the runner's own data, `busy`
/// included (it is a state here, not the 409 a runner `busy` error maps to).
#[tokio::test]
async fn every_runner_state_is_passed_through_as_a_200() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let (_tmp, addr) = boot(exec_on(), &fake, false).await;
    let states = [
        r#"{"state":"exited","exit_code":3,"signal":null,"output":"no\n","truncated":false,"duration_ms":40}"#,
        r#"{"state":"signaled","exit_code":null,"signal":9,"output":"","truncated":false,"duration_ms":7}"#,
        r#"{"state":"timed-out","exit_code":null,"signal":15,"output":"partial","truncated":true,"duration_ms":1004}"#,
        r#"{"state":"shell-not-found","exit_code":null,"signal":null,"output":"","truncated":false,"duration_ms":0}"#,
        r#"{"state":"busy","exit_code":null,"signal":null,"output":"","truncated":false,"duration_ms":0}"#,
    ];
    for data in states {
        fake.set_reply(&ok_reply(data));
        let resp = post_exec(addr, TERM_ID, body("ls", "sh")).await;
        assert_eq!(resp.status().as_u16(), 200, "{data}");
        assert!(no_store(&resp), "{data}");
        let v: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(
            v,
            serde_json::from_str::<serde_json::Value>(data).unwrap(),
            "{data}"
        );
    }
    // A reply that is not the exec shape is the runner speaking nonsense.
    fake.set_reply(&ok_reply(r#"{"pasted":true}"#));
    let resp = post_exec(addr, TERM_ID, body("ls", "sh")).await;
    assert_eq!(resp.status().as_u16(), 502);
}

#[tokio::test]
async fn the_old_runner_answer_is_runner_too_old_and_other_refusals_are_not() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let (_tmp, addr) = boot(exec_on(), &fake, false).await;

    fake.set_reply(&err_reply(
        "bad-request",
        "bad request: unknown variant `exec`, expected one of `list`, `launch`",
    ));
    let resp = post_exec(addr, TERM_ID, body("ls", "sh")).await;
    assert_eq!(resp.status().as_u16(), 200);
    assert!(no_store(&resp));
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(
        v,
        serde_json::json!({
            "state": "runner-too-old",
            "exit_code": null,
            "signal": null,
            "output": "",
            "truncated": false,
            "duration_ms": 0
        })
    );

    // (runner refusal, status, problem type)
    let cases = [
        (
            err_reply(
                "bad-request",
                "bad request: unknown variant `zzz`, expected one of `list`, `exec`",
            ),
            400,
            "urn:kb:errors:bad-request",
        ),
        (
            err_reply(
                "bad-request",
                "bad request: unknown variant `fs_diff`, expected one of `list`",
            ),
            400,
            "urn:kb:errors:bad-request",
        ),
        (
            err_reply("bad-request", "bad request: command is empty"),
            400,
            "urn:kb:errors:bad-request",
        ),
        (
            err_reply("not-found", "no such session"),
            404,
            "urn:kb:errors:terminal-not-found",
        ),
    ];
    for (reply, status, urn) in cases {
        fake.set_reply(&reply);
        let resp = post_exec(addr, TERM_ID, body("ls", "sh")).await;
        assert_eq!(resp.status().as_u16(), status, "{reply}");
        assert!(no_store(&resp), "{reply}");
        assert_eq!(problem(resp).await["type"], urn, "{reply}");
    }
}

#[tokio::test]
async fn timeout_secs_is_clamped_before_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let (_tmp, addr) = boot(exec_on(), &fake, false).await;
    let cases: [(u64, u64); 5] = [(0, 1), (1, 1), (45, 45), (120, 120), (500, 120)];
    for (asked, _) in cases {
        let payload = serde_json::json!({"command": "ls", "shell": "sh", "timeout_secs": asked});
        let resp = post_exec(addr, TERM_ID, payload.to_string()).await;
        assert_eq!(resp.status().as_u16(), 200, "timeout {asked}");
    }
    let reqs = fake.requests();
    assert_eq!(reqs.len(), cases.len());
    for (req, (asked, sent)) in reqs.iter().zip(cases) {
        assert_eq!(req["timeout_secs"], sent, "asked {asked}");
    }
}

/// The config route cannot be used to open the tier from outside it: with
/// exec off, a token caller's `PUT /api/config` that turns it on (and
/// admits token callers) is refused, nothing changes, and the exec route
/// still answers as before.
#[tokio::test]
async fn a_token_caller_cannot_switch_exec_on_through_the_config_route() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let (_tmp, addr) = boot(tier_only(), &fake, true).await;
    let c = reqwest::Client::new();
    let bearer = format!("Bearer {FIXTURE_TOKEN}");

    let got: serde_json::Value = c
        .get(format!("http://{addr}/api/config"))
        .header("Authorization", bearer.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut opened = got["config"].clone();
    opened["terminal"]["exec"] = serde_json::json!(true);
    opened["terminal"]["refuse_token_callers"] = serde_json::json!(false);
    let resp = c
        .put(format!("http://{addr}/api/config"))
        .header("Authorization", bearer.clone())
        .json(&opened)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    assert_eq!(
        problem(resp).await["type"],
        "urn:kb:errors:terminal-config-locked"
    );

    // The live config is what it was.
    let after: serde_json::Value = c
        .get(format!("http://{addr}/api/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after["config"]["terminal"], got["config"]["terminal"]);
    let identity: serde_json::Value = c
        .get(format!("http://{addr}/api/identity"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(identity["terminal"]["exec"], false);

    // The token caller is still refused by the gate, forged Origin and
    // intent header included.
    let resp = c
        .post(exec_url(addr, TERM_ID))
        .header("Origin", origin(addr))
        .header("x-kb-intent", "terminal")
        .header("Authorization", bearer)
        .header("Content-Type", "application/json")
        .body(body("ls", "sh"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    assert_eq!(
        problem(resp).await["type"],
        "urn:kb:errors:terminal-token-refused"
    );
    // And for an admitted caller exec is still off.
    let resp = post_exec(addr, TERM_ID, body("ls", "sh")).await;
    assert_eq!(resp.status().as_u16(), 404);
    assert_eq!(
        problem(resp).await["type"],
        "urn:kb:errors:terminal-exec-disabled"
    );
    assert_eq!(fake.dials(), 0);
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

/// True iff any regular file under `dir` holds `needle`.
fn any_file_contains(dir: &std::path::Path, needle: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if any_file_contains(&path, needle) {
                return true;
            }
        } else if meta.is_file() {
            let bytes = std::fs::read(&path).unwrap_or_default();
            if bytes.windows(needle.len()).any(|w| w == needle.as_bytes()) {
                return true;
            }
        }
    }
    false
}

/// The command and its output reach the caller and nothing else: not the
/// log, not an event frame, not a file in the daemon's directories. The one
/// log line carries the id, the byte length, the state and the duration.
#[tokio::test]
async fn the_command_and_its_output_are_never_logged_emitted_or_stored() {
    const LOG_TERM: &str = "logterm01";
    const COMMAND: &str = "echo synthetic-exec-command-sentinel-7c1d";
    const OUTPUT: &str = "synthetic-exec-output-sentinel-4e9a";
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

    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.set_reply(&ok_reply(
        &serde_json::json!({
            "state": "exited",
            "exit_code": 0,
            "signal": null,
            "output": OUTPUT,
            "truncated": false,
            "duration_ms": 12
        })
        .to_string(),
    ));
    let (daemon_dir, addr) = boot(exec_on(), &fake, false).await;

    let mut stream = reqwest::Client::new()
        .get(format!("http://{addr}/api/events"))
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status().as_u16(), 200);
    let collector = tokio::spawn(async move {
        let mut raw = String::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(1500);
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

    let resp = post_exec(addr, LOG_TERM, body(COMMAND, "sh")).await;
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["output"], OUTPUT, "the caller does get the output");
    // An invalid command is refused without being repeated anywhere either.
    let refused = format!("{COMMAND}\nrm");
    let resp = post_exec(addr, LOG_TERM, body(&refused, "sh")).await;
    assert_eq!(resp.status().as_u16(), 400);
    assert!(!resp.text().await.unwrap().contains("sentinel"));

    let frames = collector.await.unwrap();
    for needle in [COMMAND, "synthetic-exec-command-sentinel", OUTPUT] {
        assert!(
            !frames.contains(needle),
            "exec text must never ride an event frame"
        );
        assert!(
            !any_file_contains(daemon_dir.path(), needle),
            "exec text must never be written under the daemon's directories"
        );
    }

    let logged = String::from_utf8_lossy(&capture.buf.lock().unwrap()).into_owned();
    assert!(
        logged.contains("capture-test-marker"),
        "the capture must retain log lines; got: {logged}"
    );
    assert!(
        !logged.contains("synthetic-exec-command-sentinel"),
        "the command must never reach the log stream"
    );
    assert!(
        !logged.contains(OUTPUT),
        "the output must never reach the log stream"
    );
    let line = logged
        .lines()
        .find(|l| l.contains("terminal exec") && l.contains(LOG_TERM))
        .unwrap_or_else(|| panic!("one exec log line names the terminal; got: {logged}"));
    assert!(
        line.contains(&format!("command_bytes={}", COMMAND.len())),
        "{line}"
    );
    assert!(line.contains("exited"), "{line}");
    assert!(line.contains("duration_ms=12"), "{line}");
}
