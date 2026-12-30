//! kbt2 DISP14 route tests: the operator-only dispatch mutations
//! (`approve`, `deny`, `pause`, `resume`, `hands-off`, `stop-chain`), the
//! policy read and the session card's `control` lane, over a hand-seeded
//! ledger.
//!
//! Every mutation test asserts three things together: what the response
//! said, what the ledger bytes did (exactly one new line per row), and how
//! many `dispatch.updated` frames the SSE stream carried.
use crate::common;

use futures::StreamExt;
use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ServerSection, TerminalSection, UiSection,
};
use kb_core::dispatch::{
    Actor, Consent, DispatchLedger, FromKind, Kind, NewRow, OutcomeState, Strength, Target,
};
use kb_core::paths::KbPaths;
use kb_core::storage::sqlite::{Db, SessionRow};
use kb_core::types::KbName;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TOKEN: &str = "test-token-dispatch-ops-fixture";

fn kb_section(path: std::path::PathBuf) -> KbSection {
    KbSection {
        path,
        reconcile_secs: None,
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
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    }
}

/// Boot with `[dispatch] enabled = dispatch` and `[terminal] enabled =
/// terminal` (the operator gate needs the terminal tier on). The ledger is
/// seeded BEFORE boot so the daemon's lazy handle sees it.
async fn boot(
    dispatch: bool,
    terminal: bool,
    seed: impl FnOnce(&KbPaths),
) -> (tempfile::TempDir, std::net::SocketAddr, KbPaths) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    let daemon_name = format!(
        "test-dispatch-ops-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
    let mut cfg = KbConfig {
        reader: Default::default(),
        guest: Default::default(),
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        server: ServerSection::default(),
        ui: UiSection::default(),
        indexer: Default::default(),
        share: Default::default(),
        webhooks: None,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        storage: Default::default(),
        retention: Default::default(),
        backup: Default::default(),
        identity: Default::default(),
        memory: Default::default(),
        kb: kb_map,
        projects: Default::default(),
        host_paths: Default::default(),
        sessions: Default::default(),
        terminal: TerminalSection {
            enabled: Some(terminal),
            ..Default::default()
        },
        dispatch: Default::default(),
        ebook: None,
    };
    cfg.dispatch.enabled = Some(dispatch);
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), TOKEN).unwrap();
    seed(&paths);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr, paths)
}

fn session(id: &str, harness: &str) -> Actor {
    Actor {
        kind: FromKind::Session,
        id: id.into(),
        harness: harness.into(),
        strength: Strength::Claimed,
    }
}

fn operator() -> Actor {
    Actor {
        kind: FromKind::Operator,
        id: "operator".into(),
        harness: String::new(),
        strength: Strength::Operator,
    }
}

fn target(sid: &str, harness: &str, cwd: &str) -> Target {
    Target {
        session_id: Some(sid.into()),
        term_id: None,
        harness: harness.into(),
        cwd_basename: cwd.into(),
    }
}

const PENDING_TEXT: &str = "please run the migration now";

/// The seeded ledger (ids are `d-<seq>`):
///
/// ```text
/// d-1 send    s-aa11(claude) -> s-bb22(omp)  operator consent  : pending-operator
/// d-2 outcome queued of d-1 (NO approve)                       : still pending-operator
/// d-3 send    s-aa11(claude) -> s-cc33(codex) free             : queued
/// d-4 start   operator -> new claude session  free             : queued   (chain root)
/// d-5 send    s-bb22 -> s-cc33, parent d-4, depth 1, operator  : pending-operator
/// d-6 ask     s-cc33 -> s-dd44, parent d-5, depth 2, free      : queued
/// d-7 send    s-bb22 -> s-ee55, parent d-4, depth 1, free      : delivered
/// d-8 outcome delivered of d-7
/// ```
fn seed(paths: &KbPaths) {
    let l = DispatchLedger::open(paths).unwrap();
    let mut n = NewRow::new(100, Kind::Send, session("s-aa11", "claude"));
    n.to = Some(target("s-bb22", "omp", "repo"));
    n.consent = Consent::Operator;
    n.body_raw = Some(PENDING_TEXT);
    l.append(n).unwrap();
    let mut o = NewRow::new(101, Kind::Outcome, operator());
    o.of = Some("d-1".into());
    o.state = Some(OutcomeState::Queued);
    l.append(o).unwrap();
    let mut n = NewRow::new(102, Kind::Send, session("s-aa11", "claude"));
    n.to = Some(target("s-cc33", "codex", "repo"));
    n.consent = Consent::Free;
    n.body_raw = Some("free errand");
    l.append(n).unwrap();
    let mut n = NewRow::new(103, Kind::Start, operator());
    n.to = Some(Target {
        session_id: None,
        term_id: None,
        harness: "claude".into(),
        cwd_basename: "other".into(),
    });
    n.consent = Consent::Free;
    n.body_raw = Some("start the chain");
    l.append(n).unwrap();
    let mut n = NewRow::new(104, Kind::Send, session("s-bb22", "omp"));
    n.to = Some(target("s-cc33", "codex", "repo"));
    n.parent = Some("d-4".into());
    n.root = Some("d-4".into());
    n.depth = 1;
    n.consent = Consent::Operator;
    n.body_raw = Some("child needing a tap");
    l.append(n).unwrap();
    let mut n = NewRow::new(105, Kind::Ask, session("s-cc33", "codex"));
    n.to = Some(target("s-dd44", "claude", "repo"));
    n.parent = Some("d-5".into());
    n.root = Some("d-4".into());
    n.depth = 2;
    n.consent = Consent::Free;
    n.body_raw = Some("which branch?");
    l.append(n).unwrap();
    let mut n = NewRow::new(106, Kind::Send, session("s-bb22", "omp"));
    n.to = Some(target("s-ee55", "claude", "repo"));
    n.parent = Some("d-4".into());
    n.root = Some("d-4".into());
    n.depth = 1;
    n.consent = Consent::Free;
    n.body_raw = Some("already delivered");
    l.append(n).unwrap();
    let mut o = NewRow::new(107, Kind::Outcome, operator());
    o.of = Some("d-7".into());
    o.state = Some(OutcomeState::Delivered);
    l.append(o).unwrap();
}

/// `seed` plus d-9: a RECENT pending `ask` (a kind that carries no text and
/// has no delivery path yet, so an approve is exactly one row) and d-10: a
/// recent pending `send` whose raw text lives nowhere (what a daemon restart
/// leaves behind).
fn seed_recent(paths: &KbPaths) {
    seed(paths);
    let l = DispatchLedger::open(paths).unwrap();
    let now = chrono::Utc::now().timestamp();
    let mut n = NewRow::new(now, Kind::Ask, session("s-cc33", "codex"));
    n.to = Some(target("s-dd44", "claude", "repo"));
    n.consent = Consent::Operator;
    n.body_raw = Some("which branch should I use?");
    l.append(n).unwrap();
    let mut n = NewRow::new(now, Kind::Send, session("s-aa11", "claude"));
    n.to = Some(target("s-bb22", "omp", "repo"));
    n.consent = Consent::Operator;
    n.body_raw = Some("text that only lived in memory");
    l.append(n).unwrap();
}

fn url(addr: std::net::SocketAddr, path: &str) -> String {
    format!("http://{addr}{path}")
}

fn origin(addr: std::net::SocketAddr) -> String {
    format!("http://{addr}")
}

/// The ledger file as raw bytes (`None` when it does not exist).
fn ledger_bytes(paths: &KbPaths) -> Option<Vec<u8>> {
    std::fs::read(paths.dispatch_ledger_file()).ok()
}

/// The ledger's parsed lines.
fn ledger_lines(paths: &KbPaths) -> Vec<Value> {
    let text = String::from_utf8(ledger_bytes(paths).unwrap_or_default()).unwrap();
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// An SSE subscription collecting every frame while the test runs.
struct Sse {
    buf: Arc<Mutex<String>>,
}

impl Sse {
    async fn start(addr: std::net::SocketAddr) -> Self {
        let buf = Arc::new(Mutex::new(String::new()));
        let sink = buf.clone();
        let resp = reqwest::Client::new()
            .get(url(addr, "/api/events"))
            .send()
            .await
            .unwrap();
        assert!(resp.status().is_success());
        tokio::spawn(async move {
            let mut stream = resp.bytes_stream();
            while let Some(Ok(bytes)) = stream.next().await {
                sink.lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&bytes));
            }
        });
        // Let the subscription (and its cold replay) settle.
        tokio::time::sleep(Duration::from_millis(300)).await;
        Sse { buf }
    }

    /// The `data:` line of every `dispatch.updated` frame seen so far, after
    /// a settle delay (the event type rides the `event:` line).
    async fn frames(&self) -> Vec<String> {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let text = self.buf.lock().unwrap().replace("\r\n", "\n");
        text.split("\n\n")
            .filter(|block| block.lines().any(|l| l.trim() == "event: dispatch.updated"))
            .flat_map(|block| {
                block
                    .lines()
                    .filter(|l| l.starts_with("data:"))
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

/// POST with the headers an operator's browser sends, minus anything in
/// `without`, plus `extra`.
async fn op_post(
    addr: std::net::SocketAddr,
    path: &str,
    body: Option<&str>,
    extra: &[(&str, &str)],
    without: &[&str],
) -> reqwest::Response {
    let mut headers: Vec<(String, String)> = vec![
        ("Origin".into(), origin(addr)),
        ("X-Kb-Intent".into(), "terminal".into()),
    ];
    headers.retain(|(k, _)| !without.iter().any(|w| w.eq_ignore_ascii_case(k)));
    for (k, v) in extra {
        headers.retain(|(hk, _)| !hk.eq_ignore_ascii_case(k));
        headers.push((k.to_string(), v.to_string()));
    }
    let mut req = reqwest::Client::new().post(url(addr, path));
    for (k, v) in headers {
        req = req.header(k, v);
    }
    if let Some(b) = body {
        req = req
            .header("Content-Type", "application/json")
            .body(b.to_string());
    }
    req.send().await.unwrap()
}

async fn ok_post(addr: std::net::SocketAddr, path: &str, body: Option<&str>) -> Value {
    let resp = op_post(addr, path, body, &[], &[]).await;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap();
    assert_eq!(status, 200, "POST {path}: {text}");
    serde_json::from_str(&text).unwrap()
}

async fn problem_code(resp: reqwest::Response, want_status: u16) -> String {
    assert_eq!(resp.status().as_u16(), want_status);
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(ct.contains("problem+json"), "content-type {ct}");
    let v: Value = resp.json().await.unwrap();
    v["code"]
        .as_str()
        .or_else(|| v["type"].as_str())
        .unwrap_or("")
        .to_string()
}

async fn get_json(addr: std::net::SocketAddr, path: &str) -> Value {
    let resp = reqwest::get(url(addr, path)).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200, "GET {path}");
    resp.json().await.unwrap()
}

async fn state_of(addr: std::net::SocketAddr, id: &str) -> String {
    get_json(addr, &format!("/api/dispatch/{id}")).await["state"]
        .as_str()
        .unwrap()
        .to_string()
}

const HANDS_OFF_BODY: &str = r#"{"session_id":"s-bb22","on":true}"#;

fn all_routes() -> Vec<(&'static str, Option<&'static str>)> {
    vec![
        ("/api/dispatch/d-1/approve", None),
        ("/api/dispatch/d-1/deny", None),
        ("/api/dispatch/pause", None),
        ("/api/dispatch/resume", None),
        ("/api/dispatch/hands-off", Some(HANDS_OFF_BODY)),
        ("/api/dispatch/d-4/stop-chain", None),
    ]
}

// ---------------------------------------------------------------------------
// Off, and the gate
// ---------------------------------------------------------------------------

#[tokio::test]
async fn dispatch_off_is_a_bodiless_404_on_every_route_and_creates_no_dir() {
    let (_tmp, addr, paths) = boot(false, true, |_| {}).await;
    let sse = Sse::start(addr).await;
    for (path, body) in all_routes() {
        let resp = op_post(addr, path, body, &[], &[]).await;
        assert_eq!(resp.status().as_u16(), 404, "{path}");
        assert!(
            resp.headers().get("content-type").is_none(),
            "{path} must be bodiless"
        );
        assert!(resp.text().await.unwrap().is_empty(), "{path}");
    }
    let resp = reqwest::get(url(addr, "/api/dispatch/policy"))
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    assert!(resp.text().await.unwrap().is_empty());
    assert!(
        !paths.dispatch_dir().exists(),
        "a disabled daemon must not create the dispatch dir"
    );
    assert!(sse.frames().await.is_empty());
}

/// The brief's UNVERIFIED item, pinned as behaviour: the operator routes
/// ride the terminal gate, which needs `[terminal] enabled`. With the
/// terminal tier off they answer 404 even when dispatch is on.
#[tokio::test]
async fn terminal_tier_off_hides_the_operator_routes() {
    let (_tmp, addr, paths) = boot(true, false, seed).await;
    let before = ledger_bytes(&paths);
    for (path, body) in all_routes() {
        let resp = op_post(addr, path, body, &[], &[]).await;
        assert_eq!(resp.status().as_u16(), 404, "{path}");
    }
    assert_eq!(ledger_bytes(&paths), before);
    // The READ side does not need the terminal tier.
    assert_eq!(state_of(addr, "d-1").await, "pending-operator");
}

/// Six routes x seven refusal shapes. Every refusal is 403, appends no
/// ledger byte and emits no frame.
#[tokio::test]
async fn gate_refusal_matrix_over_every_operator_route() {
    let (_tmp, addr, paths) = boot(true, true, seed).await;
    let sse = Sse::start(addr).await;
    let before = ledger_bytes(&paths);
    let bearer = format!("Bearer {TOKEN}");
    for (path, body) in all_routes() {
        let cases: Vec<(&str, reqwest::Response)> = vec![
            (
                "token caller",
                op_post(addr, path, body, &[("Authorization", bearer.as_str())], &[]).await,
            ),
            (
                "missing Origin",
                op_post(addr, path, body, &[], &["Origin"]).await,
            ),
            (
                "foreign Origin",
                op_post(addr, path, body, &[("Origin", "https://evil.example")], &[]).await,
            ),
            (
                "artifact-suffix Origin",
                op_post(
                    addr,
                    path,
                    body,
                    &[("Origin", "http://x.artifacts.localhost")],
                    &[],
                )
                .await,
            ),
            (
                "missing intent",
                op_post(addr, path, body, &[], &["X-Kb-Intent"]).await,
            ),
            (
                "wrong intent value",
                op_post(addr, path, body, &[("X-Kb-Intent", "agent")], &[]).await,
            ),
            (
                "loopback with no Origin and no intent",
                op_post(addr, path, body, &[], &["Origin", "X-Kb-Intent"]).await,
            ),
        ];
        for (label, resp) in cases {
            assert_eq!(resp.status().as_u16(), 403, "{path}: {label}");
        }
        assert_eq!(ledger_bytes(&paths), before, "{path} touched the ledger");
    }
    assert!(
        sse.frames().await.is_empty(),
        "a refused request must not emit"
    );
}

/// A malformed body must not be answered before the gate: the extractor
/// order would otherwise leak the route to an ungated caller.
#[tokio::test]
async fn a_bad_hands_off_body_is_refused_by_the_gate_first() {
    let (_tmp, addr, _paths) = boot(true, true, seed).await;
    let resp = op_post(
        addr,
        "/api/dispatch/hands-off",
        Some("not json"),
        &[],
        &["Origin"],
    )
    .await;
    assert_eq!(resp.status().as_u16(), 403);
}

// ---------------------------------------------------------------------------
// approve / deny
// ---------------------------------------------------------------------------

#[tokio::test]
async fn approve_appends_one_operator_row_and_one_frame_and_clears_pending() {
    let (_tmp, addr, paths) = boot(true, true, seed_recent).await;
    let sse = Sse::start(addr).await;
    assert_eq!(state_of(addr, "d-9").await, "pending-operator");
    let lines_before = ledger_lines(&paths).len();

    let v = ok_post(addr, "/api/dispatch/d-9/approve", None).await;
    assert_eq!(v["ids"], serde_json::json!(["d-11"]));
    assert_eq!(v["state"], "queued");
    assert_eq!(state_of(addr, "d-9").await, "queued");

    let lines = ledger_lines(&paths);
    assert_eq!(lines.len(), lines_before + 1, "exactly one new ledger line");
    let row = lines.last().unwrap();
    assert_eq!(row["kind"], "approve");
    assert_eq!(row["of"], "d-9");
    assert_eq!(row["from"]["kind"], "operator");
    assert_eq!(row["from"]["strength"], "operator");

    let frames = sse.frames().await;
    assert_eq!(frames.len(), 1, "one frame per append: {frames:?}");
    assert!(frames[0].contains("\"of\":\"d-9\""), "{}", frames[0]);
    assert!(
        !frames[0].contains("branch"),
        "the frame carries ids and state only: {}",
        frames[0]
    );
}

#[tokio::test]
async fn approve_refuses_what_is_not_pending_and_appends_nothing() {
    let (_tmp, addr, paths) = boot(true, true, seed_recent).await;
    let sse = Sse::start(addr).await;
    let before = ledger_bytes(&paths);
    // queued (d-3), delivered (d-7), a non-act row (d-8), unknown, malformed.
    for id in ["d-3", "d-7"] {
        let resp = op_post(addr, &format!("/api/dispatch/{id}/approve"), None, &[], &[]).await;
        assert_eq!(
            problem_code(resp, 409).await,
            "dispatch-not-pending",
            "{id}"
        );
    }
    for id in ["d-8", "d-99", "x", "d-"] {
        let resp = op_post(addr, &format!("/api/dispatch/{id}/approve"), None, &[], &[]).await;
        assert_eq!(problem_code(resp, 404).await, "dispatch-unknown", "{id}");
    }
    assert_eq!(ledger_bytes(&paths), before);
    // Approving twice: the second is not pending any more.
    ok_post(addr, "/api/dispatch/d-9/approve", None).await;
    let resp = op_post(addr, "/api/dispatch/d-9/approve", None, &[], &[]).await;
    assert_eq!(problem_code(resp, 409).await, "dispatch-not-pending");
    assert_eq!(sse.frames().await.len(), 1, "refused requests emit nothing");
}

/// DISP31: an approve that cannot release the act writes NO approve row.
/// A text-bearing act whose raw text is gone is 409 `text-lost` (the ledger
/// holds only the scrubbed copy); a body on an act that carries no text is
/// 400; one past the 5-minute window is 409 `expired`, with an `expired`
/// outcome (no approve row).
#[tokio::test]
async fn approve_that_cannot_release_writes_no_approve_row() {
    let (_tmp, addr, paths) = boot(true, true, seed_recent).await;
    let sse = Sse::start(addr).await;
    // d-10: recent, but its raw text was never in this process.
    let before = ledger_bytes(&paths);
    let resp = op_post(addr, "/api/dispatch/d-10/approve", None, &[], &[]).await;
    assert_eq!(problem_code(resp, 409).await, "text-lost");
    assert_eq!(ledger_bytes(&paths), before, "nothing was written");
    assert_eq!(state_of(addr, "d-10").await, "pending-operator");
    // `text` on an act that carries none.
    let resp = op_post(
        addr,
        "/api/dispatch/d-9/approve",
        Some(r#"{"text":"x"}"#),
        &[],
        &[],
    )
    .await;
    assert_eq!(problem_code(resp, 400).await, "dispatch-bad-request");
    assert_eq!(ledger_bytes(&paths), before);
    // d-1 is from 1970: expired. Only the expiry row is written.
    let resp = op_post(addr, "/api/dispatch/d-1/approve", None, &[], &[]).await;
    assert_eq!(problem_code(resp, 409).await, "expired");
    assert_eq!(state_of(addr, "d-1").await, "expired");
    assert!(
        ledger_lines(&paths).iter().all(|r| r["kind"] != "approve"),
        "no approve row anywhere"
    );
    assert!(
        sse.frames().await.len() == 1,
        "only the expiry row emitted a frame"
    );
}

#[tokio::test]
async fn deny_takes_a_pending_or_queued_act_and_refuses_the_rest() {
    let (_tmp, addr, paths) = boot(true, true, seed).await;
    let sse = Sse::start(addr).await;
    let v = ok_post(addr, "/api/dispatch/d-1/deny", None).await;
    assert_eq!(v["ids"], serde_json::json!(["d-9"]));
    assert_eq!(v["state"], "refused:denied");
    let v = ok_post(addr, "/api/dispatch/d-3/deny", None).await;
    assert_eq!(v["state"], "refused:denied");
    let rows = ledger_lines(&paths);
    let deny = rows.last().unwrap();
    assert_eq!(deny["kind"], "deny");
    assert_eq!(deny["from"]["strength"], "operator");
    // Delivered (d-7) cannot be denied; neither can an already-denied act.
    let resp = op_post(addr, "/api/dispatch/d-7/deny", None, &[], &[]).await;
    assert_eq!(problem_code(resp, 409).await, "dispatch-not-pending");
    let resp = op_post(addr, "/api/dispatch/d-1/deny", None, &[], &[]).await;
    assert_eq!(problem_code(resp, 409).await, "dispatch-not-pending");
    let resp = op_post(addr, "/api/dispatch/d-99/deny", None, &[], &[]).await;
    assert_eq!(problem_code(resp, 404).await, "dispatch-unknown");
    assert_eq!(sse.frames().await.len(), 2);
}

/// An agent holding the shared token (or any registry token) can never
/// write an approve row: every route refuses it at the gate.
#[tokio::test]
async fn a_bearer_token_can_never_append_an_approve_row() {
    let (_tmp, addr, paths) = boot(true, true, seed).await;
    let before = ledger_bytes(&paths);
    for (path, body) in all_routes() {
        let mut req = reqwest::Client::new()
            .post(url(addr, path))
            .header("Authorization", format!("Bearer {TOKEN}"))
            .header("Origin", origin(addr))
            .header("X-Kb-Intent", "terminal");
        if let Some(b) = body {
            req = req
                .header("Content-Type", "application/json")
                .body(b.to_string());
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{path}");
    }
    assert_eq!(ledger_bytes(&paths), before);
    assert_eq!(state_of(addr, "d-1").await, "pending-operator");
}

// ---------------------------------------------------------------------------
// pause / resume / hands-off / policy
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pause_and_resume_append_policy_rows_and_repeat_as_no_ops() {
    let (_tmp, addr, paths) = boot(true, true, seed).await;
    let sse = Sse::start(addr).await;
    let p = get_json(addr, "/api/dispatch/policy").await;
    assert_eq!(p["paused"], false);
    assert_eq!(p["hands_off"], serde_json::json!([]));

    let v = ok_post(addr, "/api/dispatch/pause", None).await;
    assert_eq!(v["ids"], serde_json::json!(["d-9"]));
    assert_eq!(v["state"], "paused");
    let row = ledger_lines(&paths).last().unwrap().clone();
    assert_eq!(row["kind"], "policy");
    assert_eq!(row["reason"], "pause");
    assert_eq!(row["from"]["kind"], "operator");
    assert_eq!(row["from"]["strength"], "operator");
    // The delivery service's own reader sees it.
    assert_eq!(get_json(addr, "/api/dispatch/policy").await["paused"], true);

    // Already paused: 200, no row, no event.
    let bytes = ledger_bytes(&paths);
    let v = ok_post(addr, "/api/dispatch/pause", None).await;
    assert_eq!(v["ids"], serde_json::json!([]));
    assert_eq!(ledger_bytes(&paths), bytes);

    let v = ok_post(addr, "/api/dispatch/resume", None).await;
    assert_eq!(v["ids"], serde_json::json!(["d-10"]));
    assert_eq!(v["state"], "running");
    assert_eq!(ledger_lines(&paths).last().unwrap()["reason"], "unpause");
    assert_eq!(
        get_json(addr, "/api/dispatch/policy").await["paused"],
        false
    );
    let bytes = ledger_bytes(&paths);
    let v = ok_post(addr, "/api/dispatch/resume", None).await;
    assert_eq!(v["ids"], serde_json::json!([]));
    assert_eq!(ledger_bytes(&paths), bytes);

    assert_eq!(
        sse.frames().await.len(),
        2,
        "one frame per appended row, none for the no-ops"
    );
}

#[tokio::test]
async fn hands_off_round_trips_into_the_policy_view() {
    let (_tmp, addr, paths) = boot(true, true, seed).await;
    let sse = Sse::start(addr).await;
    let v = ok_post(addr, "/api/dispatch/hands-off", Some(HANDS_OFF_BODY)).await;
    assert_eq!(v["ids"], serde_json::json!(["d-9"]));
    assert_eq!(v["state"], "hands-off");
    let row = ledger_lines(&paths).last().unwrap().clone();
    assert_eq!(row["kind"], "policy");
    assert_eq!(row["reason"], "hands-off");
    assert_eq!(row["to"]["session_id"], "s-bb22");
    assert_eq!(row["from"]["strength"], "operator");
    let p = get_json(addr, "/api/dispatch/policy").await;
    assert_eq!(p["hands_off"], serde_json::json!(["s-bb22"]));
    assert_eq!(p["paused"], false);
    // Repeat: no-op.
    let bytes = ledger_bytes(&paths);
    let v = ok_post(addr, "/api/dispatch/hands-off", Some(HANDS_OFF_BODY)).await;
    assert_eq!(v["ids"], serde_json::json!([]));
    assert_eq!(ledger_bytes(&paths), bytes);
    // Off again.
    let v = ok_post(
        addr,
        "/api/dispatch/hands-off",
        Some(r#"{"session_id":"s-bb22","on":false}"#),
    )
    .await;
    assert_eq!(v["state"], "hands-on");
    assert_eq!(
        get_json(addr, "/api/dispatch/policy").await["hands_off"],
        serde_json::json!([])
    );
    assert_eq!(sse.frames().await.len(), 2);
}

#[tokio::test]
async fn hands_off_rejects_a_malformed_body_with_400() {
    let (_tmp, addr, paths) = boot(true, true, seed).await;
    let before = ledger_bytes(&paths);
    let long = format!(r#"{{"session_id":"{}","on":true}}"#, "a".repeat(129));
    for body in [
        "not json",
        "{}",
        r#"{"session_id":"s-bb22"}"#,
        r#"{"session_id":"has space","on":true}"#,
        r#"{"session_id":"a/b","on":true}"#,
        r#"{"session_id":"","on":true}"#,
        r#"{"session_id":"s-bb22","on":true,"extra":1}"#,
        long.as_str(),
    ] {
        let resp = op_post(addr, "/api/dispatch/hands-off", Some(body), &[], &[]).await;
        assert_eq!(
            problem_code(resp, 400).await,
            "dispatch-bad-request",
            "{body}"
        );
    }
    assert_eq!(ledger_bytes(&paths), before);
}

// ---------------------------------------------------------------------------
// stop-chain
// ---------------------------------------------------------------------------

#[tokio::test]
async fn stop_chain_stops_the_undelivered_acts_deepest_first_one_frame_each() {
    let (_tmp, addr, paths) = boot(true, true, seed).await;
    let sse = Sse::start(addr).await;
    let v = ok_post(addr, "/api/dispatch/d-4/stop-chain", None).await;
    assert_eq!(v["ids"], serde_json::json!(["d-9", "d-10", "d-11"]));
    let stops: Vec<Value> = ledger_lines(&paths).split_off(8);
    let of: Vec<&str> = stops.iter().map(|r| r["of"].as_str().unwrap()).collect();
    assert_eq!(
        of,
        vec!["d-6", "d-5", "d-4"],
        "deepest first: depth 2, depth 1, the root"
    );
    for r in &stops {
        assert_eq!(r["kind"], "stop");
        assert_eq!(r["from"]["kind"], "operator");
        assert_eq!(r["from"]["strength"], "operator");
    }
    for id in ["d-4", "d-5", "d-6"] {
        assert_eq!(state_of(addr, id).await, "cancelled", "{id}");
    }
    // Delivered is not killed; acts outside the chain are untouched.
    assert_eq!(state_of(addr, "d-7").await, "delivered");
    assert_eq!(state_of(addr, "d-3").await, "queued");
    assert_eq!(sse.frames().await.len(), 3);

    // Nothing left to stop: a 200 no-op.
    let bytes = ledger_bytes(&paths);
    let v = ok_post(addr, "/api/dispatch/d-4/stop-chain", None).await;
    assert_eq!(v["ids"], serde_json::json!([]));
    assert_eq!(ledger_bytes(&paths), bytes);
    assert_eq!(sse.frames().await.len(), 3);
}

#[tokio::test]
async fn stop_chain_404s_on_an_unknown_or_non_act_root() {
    let (_tmp, addr, paths) = boot(true, true, seed).await;
    let before = ledger_bytes(&paths);
    for id in ["d-99", "d-2", "nope"] {
        let resp = op_post(
            addr,
            &format!("/api/dispatch/{id}/stop-chain"),
            None,
            &[],
            &[],
        )
        .await;
        assert_eq!(problem_code(resp, 404).await, "dispatch-unknown", "{id}");
    }
    assert_eq!(ledger_bytes(&paths), before);
}

#[tokio::test]
async fn stop_chain_400s_on_a_mid_chain_act() {
    let (_tmp, addr, paths) = boot(true, true, seed).await;
    let before = ledger_bytes(&paths);
    // d-5 is a child of the d-4 thread.
    let resp = op_post(addr, "/api/dispatch/d-5/stop-chain", None, &[], &[]).await;
    assert_eq!(problem_code(resp, 400).await, "dispatch-bad-request");
    assert_eq!(ledger_bytes(&paths), before);
}

// ---------------------------------------------------------------------------
// The card `control` lane
// ---------------------------------------------------------------------------

async fn beat_start(addr: std::net::SocketAddr, sid: &str) {
    let body = serde_json::json!({
        "v": 1,
        "session_id": sid,
        "harness": "claude",
        "event": "start",
        "at": chrono::Utc::now().to_rfc3339(),
    });
    let resp = reqwest::Client::new()
        .post(url(addr, "/api/sessions/beat"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
}

async fn card(addr: std::net::SocketAddr, sid: &str) -> Value {
    get_json(addr, &format!("/api/sessions/{sid}/card")).await
}

/// Golden: the lane on a live-only card, for a target, a sender, a session
/// the ledger never mentions, and a hands-off flip. Counts only.
#[tokio::test]
async fn card_control_lane_counts_on_empty_and_hands_off() {
    let (_tmp, addr, _paths) = boot(true, true, seed).await;
    for sid in ["s-aa11", "s-bb22", "s-cc33", "s-zz99"] {
        beat_start(addr, sid).await;
    }
    // s-aa11 sent d-1 (pending) and d-3 (queued to s-cc33).
    let c = card(addr, "s-aa11").await;
    assert_eq!(
        c["control"],
        serde_json::json!({
            "available": true, "pending_in": 0, "pending_out": 1, "queued_in": 0,
            "sent": 2, "received": 0, "hands_off": false
        })
    );
    // s-bb22 received d-1 (pending) and sent d-5 (pending) and d-7.
    let c = card(addr, "s-bb22").await;
    assert_eq!(
        c["control"],
        serde_json::json!({
            "available": true, "pending_in": 1, "pending_out": 1, "queued_in": 0,
            "sent": 2, "received": 1, "hands_off": false
        })
    );
    // s-cc33 received d-3 (queued) and d-5 (pending), sent d-6 (queued).
    let c = card(addr, "s-cc33").await;
    assert_eq!(
        c["control"],
        serde_json::json!({
            "available": true, "pending_in": 1, "pending_out": 0, "queued_in": 1,
            "sent": 1, "received": 2, "hands_off": false
        })
    );
    // Empty: no act mentions it. Available, all zero.
    let c = card(addr, "s-zz99").await;
    assert_eq!(
        c["control"],
        serde_json::json!({
            "available": true, "pending_in": 0, "pending_out": 0, "queued_in": 0,
            "sent": 0, "received": 0, "hands_off": false
        })
    );
    // The text line carries counts and no row text.
    let text = c["text"].as_str().unwrap();
    assert!(
        text.contains("control: 0 pending in, 0 pending out, 0 queued in, sent 0, received 0"),
        "{text}"
    );
    // Hands-off flips the flag (and the text line).
    ok_post(addr, "/api/dispatch/hands-off", Some(HANDS_OFF_BODY)).await;
    let c = card(addr, "s-bb22").await;
    assert_eq!(c["control"]["hands_off"], true);
    assert!(c["text"].as_str().unwrap().contains(", hands-off"));
    let body = c.to_string();
    for leak in [PENDING_TEXT, "child needing a tap", "free errand"] {
        assert!(
            !body.contains(leak),
            "row text leaked into the card: {leak}"
        );
    }
}

/// The capture-backed path (a `sessions` row exists) carries the same lane.
#[tokio::test]
async fn card_control_lane_on_a_capture_backed_card() {
    let (_tmp, addr, paths) = boot(true, true, seed).await;
    {
        let mut db = Db::open(&paths.kb_sqlite(&KbName::new("smoke").unwrap())).unwrap();
        db.sessions_upsert(&SessionRow {
            artifact_id: "art-bb22".into(),
            session_id: "s-bb22".into(),
            started_at: 1_000,
            ended_at: 1_600,
            source_relative: "sessions/session-1000-s-bb22.html".into(),
            harness: "claude".into(),
            ..Default::default()
        })
        .unwrap();
    }
    let c = card(addr, "s-bb22").await;
    assert_ne!(c["capture_pending"], true, "{c}");
    assert_eq!(c["artifact_id"], "art-bb22");
    assert_eq!(
        c["control"],
        serde_json::json!({
            "available": true, "pending_in": 1, "pending_out": 1, "queued_in": 0,
            "sent": 2, "received": 1, "hands_off": false
        })
    );
}

#[tokio::test]
async fn card_control_lane_is_unavailable_when_dispatch_is_off() {
    let (_tmp, addr, paths) = boot(false, true, |_| {}).await;
    beat_start(addr, "s-aa11").await;
    let c = card(addr, "s-aa11").await;
    assert_eq!(
        c["control"],
        serde_json::json!({
            "available": false, "reason": "dispatch disabled", "pending_in": 0,
            "pending_out": 0, "queued_in": 0, "sent": 0, "received": 0, "hands_off": false
        })
    );
    assert!(c["text"]
        .as_str()
        .unwrap()
        .contains("control: unavailable (dispatch disabled)"));
    assert!(!paths.dispatch_dir().exists());
}

// ---------------------------------------------------------------------------
// DISPSTALE: every operator write wakes the board with the closed state
// ---------------------------------------------------------------------------

/// Assert one `data:` line is the `dispatch.updated` payload of a `kind` row
/// acting on `of`, with the act now in `state`.
fn assert_frame(frame: &str, kind: &str, of: &str, state: &str) {
    let raw = frame.trim_start_matches("data:").trim();
    let v: Value = serde_json::from_str(raw).unwrap();
    let p = v.get("payload").unwrap_or(&v);
    assert_eq!(p["kind"], kind, "{p}");
    assert_eq!(p["of"], of, "{p}");
    assert_eq!(p["state"], state, "{p}");
}

#[tokio::test]
async fn approve_deny_and_expiry_each_emit_one_frame_naming_the_new_state() {
    let (_tmp, addr, _paths) = boot(true, true, seed_recent).await;
    let sse = Sse::start(addr).await;

    // Approve: the card's act leaves pending-operator.
    ok_post(addr, "/api/dispatch/d-9/approve", None).await;
    let frames = sse.frames().await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_frame(&frames[0], "approve", "d-9", "queued");

    // Deny: one more frame, state refused:denied.
    ok_post(addr, "/api/dispatch/d-10/deny", None).await;
    let frames = sse.frames().await;
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_frame(&frames[1], "deny", "d-10", "refused:denied");

    // A tap on a pending act past its 5-minute window closes it as expired
    // (409 to the caller) and wakes the board once with the closed state.
    let resp = op_post(addr, "/api/dispatch/d-1/approve", None, &[], &[]).await;
    assert_eq!(problem_code(resp, 409).await, "expired");
    let frames = sse.frames().await;
    assert_eq!(frames.len(), 3, "{frames:?}");
    assert_frame(&frames[2], "outcome", "d-1", "expired");
}
