//! kbt2 DISPHOST -- the dispatch hook and extension seams answer a host
//! caller that holds the daemon token when the daemon runs in a container.
//!
//! The daemon sees such a caller as a non-loopback peer (the bridge
//! gateway). These tests make the same shape through the REAL router: the
//! connection is loopback but carries a forged `X-Forwarded-For`, which the
//! daemon's own loopback rule (peer trusted, XFF walked) reads as an
//! outsider. `KB_ALLOW_NO_AUTH=1` is set for this whole binary so a
//! token-less outsider reaches the handler's rule instead of the 401 at
//! admission; a daemon with a token configured still 401s it first.
//! Synthetic sessions only.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, DispatchSection, KbConfig, KbSection, TerminalSection,
    UiSection,
};
use kb_core::dispatch::{DispatchLedger, Kind};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Once;
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(15);
const LEGACY: &str = "test-token-fixture-deadbeef";
const REGISTRY: &str = "alice-registry-secret-0123456789";
const OUT: (&str, &str) = ("X-Forwarded-For", "203.0.113.9");
const SID: &str = "claude-host-1";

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

static ENV: Once = Once::new();

struct Stack {
    _tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
    paths: KbPaths,
}

/// `token`: write the legacy shared token file and a one-user registry.
/// `dispatch`: the `[dispatch]` master switch.
async fn boot(token: bool, dispatch: bool) -> Stack {
    ENV.call_once(|| std::env::set_var("KB_ALLOW_NO_AUTH", "1"));
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!(
        "test-dh-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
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
        terminal: TerminalSection {
            enabled: Some(true),
            // Never a runner that happens to run on the test machine.
            runner_socket: Some(tmp.path().join("no-runner.sock")),
            ..Default::default()
        },
        dispatch: DispatchSection {
            enabled: Some(dispatch),
            permission_hook: Some(true),
            ask_hook: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    if token {
        std::fs::create_dir_all(&paths.config).unwrap();
        std::fs::write(paths.token_file(), LEGACY).unwrap();
        std::fs::write(paths.tokens_file(), format!("alice:{REGISTRY}\n")).unwrap();
    }
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    Stack {
        _tmp: tmp,
        addr,
        paths,
    }
}

#[derive(Clone, Copy, Debug)]
enum Seam {
    PermPost,
    PermPoll,
    PermGiveup,
    QuestionPost,
    QuestionPoll,
    QuestionGiveup,
    Report,
    ForkReport,
    Claim,
    Fork,
}

/// The seams a token holder is admitted to, with the status each answers
/// once past the gate (an unknown act is a 404, a filed request a 202).
const OPEN: [(Seam, u16); 10] = [
    (Seam::PermPost, 202),
    (Seam::PermPoll, 404),
    (Seam::PermGiveup, 404),
    (Seam::QuestionPost, 200),
    (Seam::QuestionPoll, 404),
    (Seam::QuestionGiveup, 404),
    (Seam::Report, 404),
    (Seam::ForkReport, 404),
    // 2026-12-15 operator ruling: claim and fork join the open seams.
    (Seam::Claim, 404),
    (Seam::Fork, 404),
];

fn req(
    addr: std::net::SocketAddr,
    seam: Seam,
    headers: &[(&str, &str)],
) -> reqwest::RequestBuilder {
    let c = reqwest::Client::new();
    let base = format!("http://{addr}/api/dispatch");
    let json_body = |b: Value| b.to_string();
    let r = match seam {
        Seam::PermPost => c.post(format!("{base}/perm")).body(json_body(json!({
            "session_id": SID, "tool_name": "Bash",
            "tool_input": {"command": "echo hi"},
        }))),
        Seam::PermPoll => c.get(format!("{base}/perm/d-99?session_id={SID}")),
        Seam::PermGiveup => c
            .post(format!("{base}/perm/d-99/giveup"))
            .body(json_body(json!({"session_id": SID}))),
        Seam::QuestionPost => c.post(format!("{base}/question")).body(json_body(json!({
            "session_id": SID,
            "questions": [{"header": "C", "question": "Pick?", "options": ["Red", "Green"]}],
        }))),
        Seam::QuestionPoll => c.get(format!("{base}/question/d-99?session_id={SID}")),
        Seam::QuestionGiveup => c
            .post(format!("{base}/question/d-99/giveup"))
            .body(json_body(json!({"session_id": SID}))),
        Seam::Report => c.post(format!("{base}/d-99/report")).body(json_body(
            json!({"session_id": SID, "outcome": "delivered"}),
        )),
        Seam::ForkReport => c
            .post(format!("{base}/d-99/fork-report"))
            .body(json_body(json!({"session_id": SID, "outcome": "failed"}))),
        Seam::Claim => c
            .post(format!("{base}/d-99/claim"))
            .body(json_body(json!({"session_id": SID}))),
        Seam::Fork => c
            .post(format!("{base}/d-99/fork"))
            .body(json_body(json!({"session_id": SID}))),
    };
    let mut r = r.header("Content-Type", "application/json");
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    r
}

async fn call(
    addr: std::net::SocketAddr,
    seam: Seam,
    headers: &[(&str, &str)],
) -> (u16, String, Value) {
    let resp = tokio::time::timeout(DEADLINE, req(addr, seam, headers).send())
        .await
        .expect("deadline")
        .unwrap();
    let st = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    let v = serde_json::from_str(&text).unwrap_or(Value::Null);
    (st, text, v)
}

fn urn(v: &Value) -> String {
    v["type"].as_str().unwrap_or_default().to_string()
}

fn refused_loopback_only(seam: Seam, st: u16, v: &Value) {
    assert_eq!(st, 403, "{seam:?}: {v}");
    assert_eq!(urn(v), "urn:kb:errors:loopback-only", "{seam:?}");
    assert!(
        v["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("loopback caller or the daemon token"),
        "{seam:?}: {v}"
    );
}

fn answer_rows(paths: &KbPaths) -> usize {
    DispatchLedger::open(paths)
        .unwrap()
        .read_rows()
        .unwrap_or_default()
        .iter()
        .filter(|r| r.kind != Kind::Outcome)
        .count()
}

#[tokio::test]
async fn a_legacy_token_caller_off_loopback_is_admitted_to_every_open_seam() {
    let s = boot(true, true).await;
    let bearer = format!("Bearer {LEGACY}");
    for (seam, want) in OPEN {
        let (st, text, v) = call(s.addr, seam, &[OUT, ("Authorization", bearer.as_str())]).await;
        assert_eq!(st, want, "{seam:?}: {text}");
        assert_ne!(urn(&v), "urn:kb:errors:loopback-only", "{seam:?}");
    }
}

#[tokio::test]
async fn a_registry_token_caller_off_loopback_is_admitted_on_either_header() {
    // One stack per header: the claim/report/fork seams share a per-session
    // rate budget, so each header gets its own ledger.
    let bearer = format!("Bearer {REGISTRY}");
    for (name, value) in [("Authorization", bearer.as_str()), ("X-Kb-Token", REGISTRY)] {
        let s = boot(true, true).await;
        for (seam, want) in OPEN {
            let (st, text, _) = call(s.addr, seam, &[OUT, (name, value)]).await;
            assert_eq!(st, want, "{seam:?} {name}: {text}");
        }
    }
}

#[tokio::test]
async fn claim_and_fork_admit_a_token_holder_off_loopback_but_not_a_header_or_nothing() {
    let s = boot(true, true).await;
    for tok in [format!("Bearer {LEGACY}"), format!("Bearer {REGISTRY}")] {
        for seam in [Seam::Claim, Seam::Fork] {
            let (st, _, v) = call(s.addr, seam, &[OUT, ("Authorization", tok.as_str())]).await;
            assert_eq!(st, 404, "{seam:?}: {v}");
            assert_eq!(urn(&v), "urn:kb:errors:dispatch-unknown", "{seam:?}: {v}");
        }
    }
    // Loopback stays past the rule too (unknown act).
    for seam in [Seam::Claim, Seam::Fork] {
        let (st, _, v) = call(s.addr, seam, &[]).await;
        assert_eq!(st, 404, "{seam:?}: {v}");
    }
}

#[tokio::test]
async fn a_token_less_outsider_is_refused_at_every_seam() {
    // A token is configured: admission itself answers 401 before any handler.
    let s = boot(true, true).await;
    for (seam, _) in OPEN {
        let (st, _, _) = call(s.addr, seam, &[OUT]).await;
        assert_eq!(st, 401, "{seam:?}");
    }
    // A bad token is a 401 as before.
    for (seam, _) in OPEN {
        let (st, _, _) = call(s.addr, seam, &[OUT, ("Authorization", "Bearer nope")]).await;
        assert_eq!(st, 401, "{seam:?}");
    }
    // No token configured and `KB_ALLOW_NO_AUTH=1`: admitted by the auth
    // layer as the token-less fallback, refused by the seam rule.
    let s = boot(false, true).await;
    for (seam, _) in OPEN {
        let (st, _, v) = call(s.addr, seam, &[OUT]).await;
        refused_loopback_only(seam, st, &v);
    }
    assert_eq!(answer_rows(&s.paths), 0, "a refused call writes nothing");
}

/// The seams, the agent proposal and every verb of `POST /api/dispatch` hold
/// a caller that carries an `Origin` to the app's own origin: a page may
/// neither launch, type, claim nor file, and may not read a poll's answer.
#[tokio::test]
async fn a_page_origin_that_is_not_the_apps_own_is_refused_at_every_seam() {
    const REFUSED: &str = "urn:kb:errors:terminal-origin-refused";
    let s = boot(false, true).await;
    let c = reqwest::Client::new();
    let base = format!("http://{}/api/dispatch", s.addr);
    // An Origin that is not text: the router's own allow-list reads it as
    // absent, so the seam's check is what answers.
    let unreadable = reqwest::header::HeaderValue::from_bytes(b"http://\xff.example").unwrap();
    for (seam, _) in OPEN {
        let resp = req(s.addr, seam, &[])
            .header("Origin", unreadable.clone())
            .send()
            .await
            .unwrap();
        let st = resp.status().as_u16();
        let v: Value = resp.json().await.unwrap();
        assert_eq!(st, 403, "{seam:?}: {v}");
        assert_eq!(urn(&v), REFUSED, "{seam:?}: {v}");
        for page in [
            "http://0123456789ab.artifacts.localhost",
            "https://evil.example",
        ] {
            let (st, text, _) = call(s.addr, seam, &[("Origin", page)]).await;
            assert_eq!(st, 403, "{seam:?} {page}: {text}");
        }
    }
    let start = json!({"kind": "start", "harness": "claude", "cwd": "/work/proj",
                    "prompt": "go", "session_id": SID});
    let send = |kind: &str| json!({"kind": kind, "to": "other-1", "text": "go", "session_id": SID});
    for (url, body) in [
        (base.clone(), start.clone()),
        (base.clone(), send("send")),
        (base.clone(), send("interrupt")),
        (base.clone(), send("ask")),
        (base.clone(), send("resume")),
        (
            base.clone(),
            json!({"kind": "reply", "of": "d-1", "text": "go", "session_id": SID}),
        ),
        (
            base.clone(),
            json!({"kind": "stop", "of": "d-1", "session_id": SID}),
        ),
        (
            format!("{base}/d-99/permit"),
            json!({"session_id": SID, "decision": "allow"}),
        ),
    ] {
        let resp = c
            .post(&url)
            .header("Origin", unreadable.clone())
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        let st = resp.status().as_u16();
        let v: Value = resp.json().await.unwrap();
        assert_eq!(st, 403, "{url} {body}: {v}");
        assert_eq!(urn(&v), REFUSED, "{url} {body}: {v}");
    }
    assert_eq!(answer_rows(&s.paths), 0, "a refused call writes nothing");

    // The app's own origin and no Origin at all reach the seams as before.
    let own = format!("http://{}", s.addr);
    for (seam, want) in OPEN {
        let (st, text, _) = call(s.addr, seam, &[("Origin", own.as_str())]).await;
        assert_eq!(st, want, "{seam:?}: {text}");
    }
    let resp = c.post(&base).body(start.to_string()).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 202);
}

/// The terminal tier under `KB_ALLOW_NO_AUTH=1`, one route per gate shape:
/// a GET, a POST and the WebSocket upgrade, plus a dispatch operator action
/// that rides the same gate. Every request carries what a client can forge:
/// a same-host `Origin` and the intent header.
// invariant:4 the terminal tier refuses a caller nobody vouched for
#[tokio::test]
async fn a_token_less_outsider_never_passes_the_terminal_gate() {
    const REFUSED: &str = "urn:kb:errors:terminal-token-refused";
    let s = boot(false, true).await;
    let origin = format!("http://{}", s.addr);
    let c = reqwest::Client::new();
    let requests = |headers: &[(&str, &str)]| {
        let base = format!("http://{}/api", s.addr);
        [
            ("list", c.get(format!("{base}/terms"))),
            ("kill", c.post(format!("{base}/terms/abcd1234/kill"))),
            (
                "ws",
                c.get(format!("{base}/terms/abcd1234/ws?ticket=deadbeef"))
                    .header("Upgrade", "websocket")
                    .header("Connection", "Upgrade")
                    .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
                    .header("Sec-WebSocket-Version", "13"),
            ),
            ("pause", c.post(format!("{base}/dispatch/pause"))),
        ]
        .map(|(name, mut r)| {
            r = r
                .header("Origin", origin.as_str())
                .header("x-kb-intent", "terminal");
            for (k, v) in headers {
                r = r.header(*k, *v);
            }
            (name, r)
        })
    };
    let identity = |headers: &[(&str, &str)]| {
        let mut r = c.get(format!("http://{}/api/identity", s.addr));
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        r.send()
    };

    for (name, r) in requests(&[OUT]) {
        let resp = r.send().await.unwrap();
        let st = resp.status().as_u16();
        let text = resp.text().await.unwrap();
        assert_eq!(st, 403, "{name}: {text}");
        assert!(text.contains(REFUSED), "{name}: {text}");
    }
    // `/api` itself still admits the caller, and says what it is.
    let resp = identity(&[OUT]).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: Value = resp.json().await.unwrap();
    assert_eq!(v["identity_source"], "unauthenticated");
    assert_eq!(v["user"], v["operator"]);
    assert_eq!(v["terminal_admitted"], false);

    // The identity header from the trusted hop passes the caller class, and
    // so does a real loopback caller. What answers next is no runner, no
    // such ticket, or the action itself.
    let admitted: [(&[(&str, &str)], &str); 2] = [
        (&[OUT, ("Remote-User", "alice")], "header"),
        (&[], "loopback"),
    ];
    for (headers, source) in admitted {
        for (name, r) in requests(headers) {
            let resp = r.send().await.unwrap();
            let st = resp.status().as_u16();
            let text = resp.text().await.unwrap();
            assert!(!text.contains(REFUSED), "{source} {name}: {st} {text}");
            if name == "ws" {
                assert!(
                    text.contains("terminal-ticket-invalid"),
                    "{source} {name}: {st} {text}"
                );
            } else {
                assert_ne!(st, 403, "{source} {name}: {text}");
            }
        }
        let v: Value = identity(headers).await.unwrap().json().await.unwrap();
        assert_eq!(v["identity_source"], source);
        assert_eq!(v["terminal_admitted"], true, "{source}");
    }
}

#[tokio::test]
async fn a_trusted_hop_identity_header_is_refused_with_or_without_a_token() {
    // No token configured: only the Remote-User header identifies the caller.
    let s = boot(false, true).await;
    for (seam, _) in OPEN {
        let (st, _, v) = call(s.addr, seam, &[OUT, ("Remote-User", "alice")]).await;
        refused_loopback_only(seam, st, &v);
    }
    // A browser behind the proxy carries the injected shared bearer AND the
    // header: the header rung wins the ladder, so it is still refused.
    let s = boot(true, true).await;
    let bearer = format!("Bearer {LEGACY}");
    for (seam, _) in OPEN {
        let (st, _, v) = call(
            s.addr,
            seam,
            &[
                OUT,
                ("Remote-User", "alice"),
                ("Authorization", bearer.as_str()),
            ],
        )
        .await;
        refused_loopback_only(seam, st, &v);
    }
    // An explicit registry token beats the header (token before header).
    let reg = format!("Bearer {REGISTRY}");
    let (st, _, _) = call(
        s.addr,
        Seam::PermPost,
        &[OUT, ("Remote-User", "bob"), ("Authorization", reg.as_str())],
    )
    .await;
    assert_eq!(st, 202);
}

#[tokio::test]
async fn dispatch_off_is_a_bodiless_404_even_with_a_valid_token() {
    let s = boot(true, false).await;
    let bearer = format!("Bearer {LEGACY}");
    for (seam, _) in OPEN {
        let (st, text, _) = call(s.addr, seam, &[OUT, ("Authorization", bearer.as_str())]).await;
        assert_eq!((st, text.as_str()), (404, ""), "{seam:?}");
    }
}

#[tokio::test]
async fn a_token_caller_off_loopback_files_a_request_but_never_decides_it() {
    let s = boot(true, true).await;
    let bearer = format!("Bearer {LEGACY}");
    let (st, text, v) = call(
        s.addr,
        Seam::PermPost,
        &[OUT, ("Authorization", bearer.as_str())],
    )
    .await;
    assert_eq!(st, 202, "{text}");
    let id = v["id"].as_str().unwrap().to_string();
    let poll = reqwest::Client::new()
        .get(format!(
            "http://{}/api/dispatch/perm/{id}?session_id={SID}",
            s.addr
        ))
        .header("X-Forwarded-For", "203.0.113.9")
        .header("Authorization", bearer.as_str())
        .send()
        .await
        .unwrap();
    assert_eq!(poll.status().as_u16(), 200);
    let a: Value = reqwest::Client::new()
        .get(format!("http://{}/api/dispatch/{id}", s.addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let (tool, sha) = (
        a["answers"]["tool"].as_str().unwrap().to_string(),
        a["answers"]["args_sha"].as_str().unwrap().to_string(),
    );
    let body = json!({"decision": "allow", "tool": tool, "args_sha": sha});
    let decide = |forged: bool| {
        let mut r = reqwest::Client::new()
            .post(format!("http://{}/api/dispatch/{id}/perm-decision", s.addr))
            .header("Authorization", bearer.as_str())
            .header("Content-Type", "application/json")
            .header("Origin", format!("http://{}", s.addr))
            .header("x-kb-intent", "terminal")
            .body(body.to_string());
        if forged {
            r = r.header("X-Forwarded-For", "203.0.113.9");
        }
        r
    };
    // The baseline: a token caller on loopback is refused by the terminal
    // tier. Off loopback it is refused the same way (same status, same URN).
    let base = decide(false).send().await.unwrap();
    let (bs, bv) = (
        base.status().as_u16(),
        base.json::<Value>().await.unwrap_or(Value::Null),
    );
    assert_eq!(bs, 403, "{bv}");
    let off = decide(true).send().await.unwrap();
    let (os, ov) = (
        off.status().as_u16(),
        off.json::<Value>().await.unwrap_or(Value::Null),
    );
    assert_eq!((os, urn(&ov)), (bs, urn(&bv)), "{ov}");
    assert_ne!(urn(&ov), "urn:kb:errors:loopback-only");
    // Approve, deny and pause are the same tier: refused for a token holder.
    for path in [
        format!("{id}/approve"),
        format!("{id}/deny"),
        "pause".into(),
    ] {
        let r = reqwest::Client::new()
            .post(format!("http://{}/api/dispatch/{path}", s.addr))
            .header("X-Forwarded-For", "203.0.113.9")
            .header("Authorization", bearer.as_str())
            .header("Origin", format!("http://{}", s.addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 403, "{path}");
    }
    let rows = DispatchLedger::open(&s.paths)
        .unwrap()
        .read_rows()
        .unwrap_or_default();
    assert!(rows
        .iter()
        .all(|r| !matches!(r.kind, Kind::Approve | Kind::Deny)));
}
