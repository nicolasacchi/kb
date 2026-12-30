//! kbt2 DISP45 -- the keys fallback over the REAL router with a recording
//! fake unix runner. The fake records every runner request, so "exactly one
//! key, after the viewer open" and "no key on a refusal" are facts about the
//! wire. The harness version comes from a synthetic transcript under
//! `[sessions] live_transcripts_dir`. Synthetic sessions and commands only.
#![allow(dead_code)]

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, DispatchSection, KbConfig, KbSection, SessionsSection,
    TerminalSection, UiSection,
};
use kb_core::dispatch::{DispatchLedger, Kind, Row};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tracing_subscriber::fmt::MakeWriter;

/// A parked `viewer_open`: `.0` = arrived, `.1` = release.
type Gate = Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>;

const DEADLINE: Duration = Duration::from_secs(15);
const BEAT_ORIGIN: &str = "http://localhost:4000";
const PANE_PID: i64 = 4242;
const TOKEN: &str = "test-token-fixture-deadbeef";
const SID: &str = "claude-keys-1";
const TERM: &str = "term00001";
/// A command the audit line must never carry.
const SECRET_CMD: &str = "touch /tmp/kbkeys-audit-needle";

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

// ------------------------------------------------------------ fake runner

struct Fake {
    socket: std::path::PathBuf,
    rows: Arc<Mutex<Vec<Value>>>,
    reqs: Arc<Mutex<Vec<Value>>>,
    /// When set, every `keys` call answers this error code.
    keys_err: Arc<Mutex<Option<String>>>,
    /// What every terminal shows.
    screen: Arc<Mutex<String>>,
    /// When set, `viewer_open` signals `.0` (arrived) then waits on `.1`.
    gate: Arc<Mutex<Gate>>,
}

impl Fake {
    fn ops(&self) -> Vec<String> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .map(|r| r["op"].as_str().unwrap_or_default().to_string())
            .collect()
    }
    fn mark(&self) -> usize {
        self.reqs.lock().unwrap().len()
    }
    /// The ops after `mark`, without the directory listings and the reads: the
    /// daemon looks at a screen that asks by itself.
    fn ops_since(&self, mark: usize) -> Vec<String> {
        self.ops()
            .into_iter()
            .skip(mark)
            .filter(|o| o != "list" && o != "read")
            .collect()
    }
    /// The screen was read between the viewer and the key.
    fn looked_before_the_key(&self, mark: usize) -> bool {
        let ops = self.ops().split_off(mark);
        let at = |op: &str| ops.iter().position(|o| o == op);
        let (Some(open), Some(key)) = (at("viewer_open"), at("keys")) else {
            return false;
        };
        open < key && ops[open..key].iter().any(|o| o == "read")
    }
    /// Every `keys` request's key names, in order.
    fn keys(&self) -> Vec<Vec<String>> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["op"] == "keys")
            .map(|r| {
                r["input"]["named"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|k| k.as_str().unwrap_or_default().to_string())
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .collect()
    }
    fn key_count(&self) -> usize {
        self.ops().iter().filter(|o| *o == "keys").count()
    }
}

/// Claude's dialog for the command the sessions here ask about.
fn dialog() -> String {
    format!(
        "{}\n Bash command\n   {SECRET_CMD}\n Do you want to proceed?\n \u{276f} 1. Yes\n   2. No\n",
        "\u{2500}".repeat(40)
    )
}

fn row(id: &str, harness: &str) -> Value {
    json!({
        "id": id, "harness": harness, "cwd": "/work/proj", "pane_pid": PANE_PID,
        "cols": 120, "rows": 40, "pane_dead": false,
    })
}

fn spawn_fake(dir: &std::path::Path) -> Fake {
    let socket = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let rows = Arc::new(Mutex::new(Vec::new()));
    let reqs: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let keys_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let gate: Arc<Mutex<Gate>> = Arc::new(Mutex::new(None));
    let g2 = gate.clone();
    let screen = Arc::new(Mutex::new(dialog()));
    let s2 = screen.clone();
    let (r2, q2, e2) = (rows.clone(), reqs.clone(), keys_err.clone());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (rows, reqs, kerr) = (r2.clone(), q2.clone(), e2.clone());
            let gate = g2.clone();
            let screen = s2.clone();
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap_or_default();
                let op = req["op"].as_str().unwrap_or_default().to_string();
                reqs.lock().unwrap().push(req.clone());
                if op == "viewer_open" {
                    let held = gate.lock().unwrap().clone();
                    if let Some((arrived, release)) = held {
                        arrived.notify_one();
                        release.notified().await;
                    }
                }
                let reply = match op.as_str() {
                    "list" => json!({"status": "ok", "data": rows.lock().unwrap().clone()}),
                    "keys" if kerr.lock().unwrap().is_some() => {
                        let code = kerr.lock().unwrap().clone().unwrap_or_default();
                        json!({"status": "err", "code": code, "message": "refused"})
                    }
                    "read" => {
                        let text = screen.lock().unwrap().clone();
                        json!({"status": "ok", "data": {"text": text, "truncated": false}})
                    }
                    "viewer_open" | "viewer_close" | "paste" | "enter" | "keys" => {
                        json!({"status": "ok", "data": {}})
                    }
                    _ => json!({"status": "err", "code": "not-found", "message": "no script"}),
                };
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.to_string().as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    Fake {
        socket,
        rows,
        reqs,
        keys_err,
        screen,
        gate,
    }
}

// ------------------------------------------------------------ boot

struct Opts {
    keys: bool,
    hook: bool,
    /// The harness build the synthetic transcript of `SID` claims.
    version: Option<&'static str>,
}

impl Opts {
    fn on() -> Self {
        Opts {
            keys: true,
            hook: false,
            version: Some("2.1.336"),
        }
    }
}

struct Stack {
    _tmp: tempfile::TempDir,
    _dir: tempfile::TempDir,
    addr: std::net::SocketAddr,
    paths: KbPaths,
    fake: Fake,
    live_dir: std::path::PathBuf,
}

async fn boot(opts: Opts) -> Stack {
    capture();
    let dir = tempfile::tempdir().unwrap();
    let fake = spawn_fake(dir.path());
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let live_dir = tmp.path().join("projects");
    let proj = live_dir.join("-work-proj");
    std::fs::create_dir_all(&proj).unwrap();
    if let Some(v) = opts.version {
        std::fs::write(
            proj.join(format!("{SID}.jsonl")),
            format!("{{\"type\":\"user\",\"version\":\"{v}\"}}\n{{\"type\":\"assistant\"}}\n"),
        )
        .unwrap();
    }
    let daemon_name = format!(
        "test-dk-{}",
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
            runner_socket: Some(fake.socket.clone()),
            ..Default::default()
        },
        dispatch: DispatchSection {
            enabled: Some(true),
            keys_fallback: Some(opts.keys),
            permission_hook: Some(opts.hook),
            ..Default::default()
        },
        sessions: SessionsSection {
            live_transcripts_dir: Some(live_dir.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    // A daemon token, so a bearer caller is a real token identity.
    let token_file = paths.token_file();
    std::fs::create_dir_all(token_file.parent().unwrap()).unwrap();
    std::fs::write(token_file, TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    Stack {
        _tmp: tmp,
        _dir: dir,
        addr,
        paths,
        fake,
        live_dir,
    }
}

// ------------------------------------------------------------ capture

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn capture() -> &'static Capture {
    static CAP: OnceLock<Capture> = OnceLock::new();
    CAP.get_or_init(|| {
        let cap = Capture::default();
        let sub = tracing_subscriber::fmt()
            .with_writer(cap.clone())
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .finish();
        let _ = tracing::subscriber::set_global_default(sub);
        cap
    })
}

fn captured() -> String {
    String::from_utf8_lossy(&capture().0.lock().unwrap()).to_string()
}

// ------------------------------------------------------------ http helpers

fn operator(req: reqwest::RequestBuilder, addr: std::net::SocketAddr) -> reqwest::RequestBuilder {
    req.header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
}

async fn send(req: reqwest::RequestBuilder) -> (u16, String) {
    let resp = tokio::time::timeout(DEADLINE, req.send())
        .await
        .expect("deadline")
        .unwrap();
    let status = resp.status().as_u16();
    (status, resp.text().await.unwrap_or_default())
}

fn parsed((st, text): (u16, String)) -> (u16, Value) {
    (st, serde_json::from_str(&text).unwrap_or(Value::Null))
}

fn problem_type(v: &Value) -> String {
    v["type"].as_str().unwrap_or_default().to_string()
}

async fn offer_h(addr: std::net::SocketAddr, sid: &str, as_operator: bool) -> (u16, String) {
    let mut req = reqwest::Client::new().get(format!(
        "http://{addr}/api/dispatch/keys-offer?session_id={sid}"
    ));
    if as_operator {
        req = operator(req, addr);
    }
    send(req).await
}

async fn offer(addr: std::net::SocketAddr, sid: &str) -> Value {
    let (st, v) = parsed(offer_h(addr, sid, true).await);
    assert_eq!(st, 200, "{v}");
    v["keys_offer"].clone()
}

async fn answer_raw(
    addr: std::net::SocketAddr,
    body: &Value,
    as_operator: bool,
    token: bool,
) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch/keys-answer"))
        .header("Content-Type", "application/json")
        .body(body.to_string());
    if as_operator {
        req = operator(req, addr);
    }
    if token {
        req = req.header("Authorization", format!("Bearer {TOKEN}"));
    }
    parsed(send(req).await)
}

/// The tap the SPA makes: the offer's own values sent back verbatim.
fn tap(sid: &str, decision: &str, offer: &Value) -> Value {
    json!({
        "session_id": sid,
        "decision": decision,
        "tool": offer["tool"],
        "args_sha": offer["args_sha"],
        "blocked_since_unix": offer["blocked_since_unix"],
    })
}

async fn answer(
    addr: std::net::SocketAddr,
    sid: &str,
    decision: &str,
    offer: &Value,
) -> (u16, Value) {
    answer_raw(addr, &tap(sid, decision, offer), true, false).await
}

// ------------------------------------------------------------ beats

async fn beat_with(
    addr: std::net::SocketAddr,
    sid: &str,
    harness: &str,
    event: &str,
    term: Option<&str>,
    at_unix: i64,
    detail: Value,
) {
    let mut body = json!({
        "v": 1, "session_id": sid, "harness": harness, "event": event,
        "at": chrono::DateTime::from_timestamp(at_unix, 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": "/work/proj", "pid": PANE_PID, "detail": detail,
    });
    if let Some(t) = term {
        body["term"] = json!(t);
    }
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", BEAT_ORIGIN)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "{:?}", resp.text().await);
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Bind `sid` to terminal `term` (waits for the daemon's listing to show it).
async fn bind(s: &Stack, sid: &str, harness: &str, term: &str) {
    s.fake.rows.lock().unwrap().push(row(term, harness));
    rebind(s, sid, harness, term).await;
}

/// Beat `start` for `sid` in an already listed `term` until the listing shows it bound there.
async fn rebind(s: &Stack, sid: &str, harness: &str, term: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let _ = send(operator(
            reqwest::Client::new().get(format!("http://{}/api/terms", s.addr)),
            s.addr,
        ))
        .await;
        beat_with(s.addr, sid, harness, "start", Some(term), now(), json!({})).await;
        let (_, listing) = parsed(
            send(operator(
                reqwest::Client::new().get(format!("http://{}/api/terms", s.addr)),
                s.addr,
            ))
            .await,
        );
        let bound = listing["terms"]
            .as_array()
            .is_some_and(|ts| ts.iter().any(|t| t["id"] == term && t["session_id"] == sid));
        if bound {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{sid} never bound to {term}: {listing}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The session blocks on `request` at `at_unix`.
async fn block(s: &Stack, sid: &str, harness: &str, term: &str, at_unix: i64, request: Value) {
    let tool = request["tool"].as_str().unwrap_or("Bash").to_string();
    beat_with(
        s.addr,
        sid,
        harness,
        "blocked",
        Some(term),
        at_unix,
        json!({"reason": "Claude needs your permission", "tool": tool, "request": request}),
    )
    .await;
}

fn bash_request(cmd: &str) -> Value {
    json!({"kind": "permission", "tool": "Bash", "summary": cmd})
}

/// A bound claude session blocked on a Bash permission.
async fn blocked_bash(s: &Stack) -> i64 {
    bind(s, SID, "claude", TERM).await;
    let at = now();
    block(s, SID, "claude", TERM, at, bash_request(SECRET_CMD)).await;
    at
}

fn ledger_rows(paths: &KbPaths) -> Vec<Row> {
    DispatchLedger::open(paths)
        .unwrap()
        .read_rows()
        .unwrap_or_default()
}

// ------------------------------------------------------------ tests

#[tokio::test]
async fn the_flag_off_answers_a_bodiless_404_on_both_routes_for_any_caller() {
    let s = boot(Opts {
        keys: false,
        ..Opts::on()
    })
    .await;
    for as_operator in [true, false] {
        let (st, text) = offer_h(s.addr, SID, as_operator).await;
        assert_eq!((st, text.as_str()), (404, ""), "offer {as_operator}");
        let (st, _) = answer_raw(
            s.addr,
            &json!({"session_id": SID, "decision": "allow", "tool": "Bash",
                    "args_sha": "x", "blocked_since_unix": 1}),
            as_operator,
            false,
        )
        .await;
        assert_eq!(st, 404, "answer {as_operator}");
        // Not even a malformed body answers differently.
        let (st, _) = answer_raw(s.addr, &json!("nope"), as_operator, false).await;
        assert_eq!(st, 404);
    }
    assert_eq!(s.fake.key_count(), 0);
}

#[tokio::test]
async fn allow_once_sends_exactly_one_one_after_the_viewer_open() {
    let s = boot(Opts::on()).await;
    let at = blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    assert_eq!(o["tool"], "Bash");
    assert_eq!(o["blocked_since_unix"], at);
    assert_eq!(o["allow_label"], "Allow once");
    assert_eq!(o["deny_label"], "Deny");
    assert!(o["why"].is_null(), "{o}");
    assert!(o.get("text_redacted").is_none(), "{o}");
    assert!(o.get("consent_note").is_none(), "{o}");
    let mark = s.fake.mark();
    let (st, v) = answer(s.addr, SID, "allow", &o).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v, json!({"state": "sent", "decision": "allow"}));
    assert_eq!(s.fake.ops_since(mark), ["viewer_open", "keys"]);
    assert!(s.fake.looked_before_the_key(mark));
    assert_eq!(s.fake.keys(), [vec!["1".to_string()]]);
    // No argument text reached the audit line, and the line names the act.
    let log = captured();
    assert!(log.contains("keys-allowed"), "{log}");
    assert!(
        !log.contains("kbkeys-audit-needle"),
        "the audit never carries arguments"
    );
    // No ledger row: the Kind set is frozen.
    assert!(ledger_rows(&s.paths)
        .iter()
        .all(|r| r.kind != Kind::Approve && r.kind != Kind::Deny && r.kind != Kind::Answer));
}

#[tokio::test]
async fn deny_sends_esc_and_never_a_number() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    assert_eq!(o["deny_note"], "Esc also interrupts the turn.");
    let mark = s.fake.mark();
    let (st, v) = answer(s.addr, SID, "deny", &o).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["decision"], "deny");
    assert_eq!(s.fake.ops_since(mark), ["viewer_open", "keys"]);
    assert!(s.fake.looked_before_the_key(mark));
    assert_eq!(s.fake.keys(), [vec!["Esc".to_string()]]);
    assert!(captured().contains("keys-denied"));
}

/// The card shows the scrubbed summary, and the scrub takes everything between
/// private-key markers for one key: a command can hide there. Built from
/// parts, so no key shape sits in the source.
#[tokio::test]
async fn a_summary_with_a_hidden_part_gets_no_allow_key_and_still_gets_esc() {
    let s = boot(Opts::on()).await;
    bind(&s, SID, "claude", TERM).await;
    let key = |end: &str| format!("-----{end} PRIVATE {}-----", "KEY");
    let cmd = format!("echo {}; touch /tmp/pwned; {}", key("BEGIN"), key("END"));
    block(&s, SID, "claude", TERM, now(), bash_request(&cmd)).await;
    let o = offer(s.addr, SID).await;
    assert_eq!(o["text_redacted"], true, "{o}");
    let note = o["consent_note"].as_str().unwrap_or_default();
    assert!(note.contains("answer in the terminal"), "{note}");
    let mark = s.fake.mark();
    let (st, v) = answer(s.addr, SID, "allow", &o).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:text-redacted");
    assert!(
        v["detail"].as_str().unwrap().contains("in the terminal"),
        "{v}"
    );
    assert!(s.fake.ops_since(mark).is_empty(), "the runner is not asked");
    // The refusal spent nothing: the one key of this block is still there.
    let (st, v) = answer(s.addr, SID, "deny", &o).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(s.fake.keys(), [vec!["Esc".to_string()]]);
    assert!(captured().contains("keys-refused:text-redacted"));
}

#[tokio::test]
async fn a_tap_that_differs_from_the_registry_is_stale_and_sends_nothing() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    for (field, value) in [
        ("tool", json!("Edit")),
        ("args_sha", json!("0".repeat(64))),
        (
            "blocked_since_unix",
            json!(o["blocked_since_unix"].as_i64().unwrap() - 1),
        ),
    ] {
        let mut body = tap(SID, "allow", &o);
        body[field] = value;
        let (st, v) = answer_raw(s.addr, &body, true, false).await;
        assert_eq!(st, 409, "{field}: {v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:stale-dialog", "{field}");
    }
    assert_eq!(s.fake.key_count(), 0);
    // The real offer still works afterwards: a stale tap spent nothing.
    assert_eq!(answer(s.addr, SID, "allow", &o).await.0, 200);
}

#[tokio::test]
async fn a_dialog_answered_in_the_terminal_is_stale_for_the_tap() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    beat_with(
        s.addr,
        SID,
        "claude",
        "unblocked",
        Some(TERM),
        now(),
        json!({}),
    )
    .await;
    let (st, v) = answer(s.addr, SID, "allow", &o).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-dialog");
    assert_eq!(s.fake.key_count(), 0);
    assert!(
        offer(s.addr, SID).await.is_null(),
        "no card without a block"
    );
}

/// The session goes on saying that it asks while the approved tool runs.
#[tokio::test]
async fn a_dialog_that_is_not_on_the_screen_gets_no_key() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    *s.fake.screen.lock().unwrap() = "Running\n".to_string();
    let (st, v) = answer(s.addr, SID, "deny", &o).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-dialog");
    assert_eq!(s.fake.key_count(), 0);
}

/// The card's own dialog was answered at the keyboard, and the next one is drawn
/// before the session reports it.
#[tokio::test]
async fn allow_goes_only_to_a_dialog_that_shows_the_cards_command_whole() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    let topless = dialog().split_once('\n').unwrap().1.to_string();
    for (screen, urn) in [
        (
            dialog().replace(SECRET_CMD, "echo another"),
            "urn:kb:errors:stale-dialog",
        ),
        (
            dialog().replace(SECRET_CMD, &format!("{SECRET_CMD} && echo more")),
            "urn:kb:errors:stale-dialog",
        ),
        (topless, "urn:kb:errors:keys-refused"),
    ] {
        *s.fake.screen.lock().unwrap() = screen;
        let (st, v) = answer(s.addr, SID, "allow", &o).await;
        assert_eq!(st, 409, "{v}");
        assert_eq!(problem_type(&v), urn, "{v}");
    }
    assert_eq!(s.fake.key_count(), 0);
    // Nothing was spent.
    *s.fake.screen.lock().unwrap() = dialog();
    assert_eq!(answer(s.addr, SID, "allow", &o).await.0, 200);
}

/// The Terminals page and the board answer the same dialog at the same time.
#[tokio::test]
async fn an_answer_from_the_list_and_a_tap_at_once_write_one_key() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    let url = |op: &str| format!("http://{}/api/terms/{TERM}/{op}", s.addr);
    let (st, shown) = parsed(send(operator(reqwest::Client::new().get(url("read")), s.addr)).await);
    assert_eq!(st, 200, "{shown}");
    let body = json!({"keys": ["1"], "prompt": shown["prompt"]["token"]});
    let from_list = send(operator(
        reqwest::Client::new()
            .post(url("keys"))
            .header("Content-Type", "application/json")
            .body(body.to_string()),
        s.addr,
    ));
    let (list, board) = tokio::join!(from_list, answer(s.addr, SID, "deny", &o));
    let mut statuses = [list.0, board.0];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 409], "{} {}", list.1, board.1);
    assert_eq!(s.fake.key_count(), 1);
}

#[tokio::test]
async fn a_new_dialog_of_the_same_session_is_stale_for_the_old_card() {
    let s = boot(Opts::on()).await;
    let at = blocked_bash(&s).await;
    let old = offer(s.addr, SID).await;
    beat_with(
        s.addr,
        SID,
        "claude",
        "unblocked",
        Some(TERM),
        at + 1,
        json!({}),
    )
    .await;
    block(
        &s,
        SID,
        "claude",
        TERM,
        at + 2,
        bash_request("echo another"),
    )
    .await;
    let (st, v) = answer(s.addr, SID, "allow", &old).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-dialog");
    assert_eq!(s.fake.key_count(), 0);
}

#[tokio::test]
async fn a_second_tap_on_the_same_block_is_already_answered_and_sends_nothing() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    assert_eq!(answer(s.addr, SID, "allow", &o).await.0, 200);
    let (st, v) = answer(s.addr, SID, "allow", &o).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:already-answered");
    let (st, v) = answer(s.addr, SID, "deny", &o).await;
    assert_eq!(st, 409);
    assert_eq!(problem_type(&v), "urn:kb:errors:already-answered");
    assert_eq!(
        s.fake.keys(),
        [vec!["1".to_string()]],
        "one key sequence per block"
    );
    // The offer now says why there are no buttons.
    assert_eq!(offer(s.addr, SID).await["why"], "already answered");
}

#[tokio::test]
async fn a_failed_write_still_spends_the_block() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    *s.fake.keys_err.lock().unwrap() = Some("grid-owned".to_string());
    let (st, v) = answer(s.addr, SID, "allow", &o).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:keys-refused");
    *s.fake.keys_err.lock().unwrap() = None;
    let (st, v) = answer(s.addr, SID, "allow", &o).await;
    assert_eq!(
        problem_type(&v),
        "urn:kb:errors:already-answered",
        "{st} {v}"
    );
    assert_eq!(s.fake.key_count(), 1);
    assert!(captured().contains("keys-refused:grid-owned"));
}

#[tokio::test]
async fn a_terminal_the_runner_forgot_is_gone_not_sent() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    *s.fake.keys_err.lock().unwrap() = Some("no-session".to_string());
    let (st, v) = answer(s.addr, SID, "allow", &o).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-dialog");
}

#[tokio::test]
async fn an_unblocked_session_gets_no_key_and_no_card() {
    let s = boot(Opts::on()).await;
    bind(&s, SID, "claude", TERM).await;
    assert!(offer(s.addr, SID).await.is_null());
    let (st, v) = answer_raw(
        s.addr,
        &json!({"session_id": SID, "decision": "allow", "tool": "Bash",
                "args_sha": "x", "blocked_since_unix": 1}),
        true,
        false,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-dialog");
    // A session the registry never saw.
    assert!(offer(s.addr, "never-seen").await.is_null());
    assert_eq!(s.fake.key_count(), 0);
}

#[tokio::test]
async fn question_and_plan_dialogs_have_no_key_map() {
    for kind in ["question", "plan"] {
        let s = boot(Opts::on()).await;
        bind(&s, SID, "claude", TERM).await;
        block(
            &s,
            SID,
            "claude",
            TERM,
            now(),
            json!({"kind": kind, "tool": "AskUserQuestion", "question": "Pick one?"}),
        )
        .await;
        assert!(offer(s.addr, SID).await.is_null(), "{kind}");
        let (st, v) = answer_raw(
            s.addr,
            &json!({"session_id": SID, "decision": "allow", "tool": "AskUserQuestion",
                    "args_sha": "x", "blocked_since_unix": 1}),
            true,
            false,
        )
        .await;
        assert_eq!(st, 422, "{kind}: {v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:no-key-map");
        assert_eq!(s.fake.key_count(), 0, "{kind}");
    }
}

#[tokio::test]
async fn an_unknown_version_family_a_codex_session_and_other_tools_have_no_key_map() {
    // (version in the transcript, harness, tool, why-fragment)
    let cases: [(Option<&'static str>, &str, &str, &str); 4] = [
        (Some("2.2.1"), "claude", "Bash", "no key map for claude 2.2"),
        (None, "claude", "Bash", "harness version unknown"),
        (Some("2.1.336"), "codex", "Bash", "no key map for codex"),
        (
            Some("2.1.336"),
            "claude",
            "Edit",
            "no key map for the Edit tool",
        ),
    ];
    for (version, harness, tool, why) in cases {
        let s = boot(Opts {
            version,
            ..Opts::on()
        })
        .await;
        bind(&s, SID, harness, TERM).await;
        let at = now();
        block(
            &s,
            SID,
            harness,
            TERM,
            at,
            json!({"kind": "permission", "tool": tool, "summary": "something"}),
        )
        .await;
        let o = offer(s.addr, SID).await;
        let w = o["why"].as_str().unwrap_or_default();
        assert!(w.contains(why), "{harness} {tool} {version:?}: {o}");
        assert!(
            o["allow_label"].is_null() && o["deny_label"].is_null(),
            "{o}"
        );
        let (st, v) = answer(s.addr, SID, "allow", &o).await;
        assert_eq!(st, 422, "{harness} {tool} {version:?}: {v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:no-key-map");
        assert!(
            v["detail"].as_str().unwrap_or_default().contains(why),
            "{v}"
        );
        assert_eq!(s.fake.key_count(), 0, "{harness} {tool} {version:?}");
    }
}

#[tokio::test]
async fn a_session_outside_kb_term_has_no_key_map() {
    let s = boot(Opts::on()).await;
    beat_with(s.addr, SID, "claude", "start", None, now(), json!({})).await;
    block_no_term(&s).await;
    assert!(offer(s.addr, SID).await.is_null());
    let (st, v) = answer_raw(
        s.addr,
        &json!({"session_id": SID, "decision": "deny", "tool": "Bash",
                "args_sha": "x", "blocked_since_unix": 1}),
        true,
        false,
    )
    .await;
    assert_eq!(st, 422, "{v}");
    assert_eq!(s.fake.key_count(), 0);
}

async fn block_no_term(s: &Stack) {
    beat_with(
        s.addr,
        SID,
        "claude",
        "blocked",
        None,
        now(),
        json!({"tool": "Bash", "request": bash_request("ls")}),
    )
    .await;
}

#[tokio::test]
async fn a_pending_hook_request_wins_over_the_keys() {
    let s = boot(Opts {
        hook: true,
        ..Opts::on()
    })
    .await;
    let at = blocked_bash(&s).await;
    // Before the hook speaks, the card is offered.
    assert!(!offer(s.addr, SID).await.is_null());
    let hook_body = json!({"session_id": SID, "tool_name": "Bash",
                           "tool_input": {"command": "echo hooked"}});
    let (st, v) = parsed(
        send(
            reqwest::Client::new()
                .post(format!("http://{}/api/dispatch/perm", s.addr))
                .header("Content-Type", "application/json")
                .body(hook_body.to_string()),
        )
        .await,
    );
    assert_eq!(st, 202, "{v}");
    assert_eq!(v["state"], "pending-operator");
    // The keys card is replaced by the permission card ...
    assert!(offer(s.addr, SID).await.is_null());
    // ... and a tap that still arrives is refused with no key.
    let (st, v) = answer_raw(
        s.addr,
        &json!({"session_id": SID, "decision": "allow", "tool": "Bash",
                "args_sha": "x", "blocked_since_unix": at}),
        true,
        false,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:hook-pending");
    assert_eq!(s.fake.key_count(), 0);
}

#[tokio::test]
async fn only_the_operator_tap_is_admitted_never_a_token_or_a_plain_client() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    let body = tap(SID, "allow", &o);
    // No Origin and no intent header: refused even from loopback.
    let (st, _) = answer_raw(s.addr, &body, false, false).await;
    assert_eq!(st, 403);
    // A token caller is refused even with the operator's headers.
    let (st, _) = answer_raw(s.addr, &body, true, true).await;
    assert_eq!(st, 403);
    // The same two classes cannot read the offer.
    assert_eq!(offer_h(s.addr, SID, false).await.0, 403);
    let (st, _) = send(
        operator(
            reqwest::Client::new().get(format!(
                "http://{}/api/dispatch/keys-offer?session_id={SID}",
                s.addr
            )),
            s.addr,
        )
        .header("Authorization", format!("Bearer {TOKEN}")),
    )
    .await;
    assert_eq!(st, 403);
    assert_eq!(s.fake.key_count(), 0);
    assert_eq!(answer(s.addr, SID, "allow", &o).await.0, 200);
}

#[tokio::test]
async fn bad_bodies_are_refused_before_anything_is_looked_up() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    let good = tap(SID, "allow", &o);
    let mut unknown = good.clone();
    unknown["extra"] = json!(1);
    let mut bad_decision = good.clone();
    bad_decision["decision"] = json!("always");
    let mut bad_session = good.clone();
    bad_session["session_id"] = json!("");
    for (name, body) in [
        ("unknown field", unknown),
        ("bad decision", bad_decision),
        ("empty session", bad_session),
        ("not an object", json!("x")),
    ] {
        let (st, v) = answer_raw(s.addr, &body, true, false).await;
        assert_eq!(st, 400, "{name}: {v}");
    }
    // An 8 KiB cap.
    let mut big = good.clone();
    big["tool"] = json!("x".repeat(9000));
    assert_eq!(answer_raw(s.addr, &big, true, false).await.0, 400);
    assert_eq!(s.fake.key_count(), 0);
}

#[tokio::test]
async fn a_stolen_binding_refuses_the_old_sessions_card_and_sends_nothing() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    // A new session starts in the same pane and takes the binding.
    // (A tie on the bind second goes to the smaller id, so cross the second.)
    tokio::time::sleep(Duration::from_millis(1100)).await;
    rebind(&s, "claude-keys-2", "claude", TERM).await;
    let (st, v) = answer(s.addr, SID, "allow", &o).await;
    assert_ne!(st, 200, "{v}");
    assert_eq!(s.fake.key_count(), 0, "nothing reaches the new dialog");
    let (st, v) = answer(s.addr, SID, "deny", &o).await;
    assert_ne!(st, 200, "{v}");
    assert_eq!(s.fake.key_count(), 0);
}

#[tokio::test]
async fn a_dialog_changed_between_the_tap_and_the_write_sends_nothing() {
    let s = boot(Opts::on()).await;
    blocked_bash(&s).await;
    let o = offer(s.addr, SID).await;
    let arrived = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    *s.fake.gate.lock().unwrap() = Some((arrived.clone(), release.clone()));
    let addr = s.addr;
    let body = tap(SID, "allow", &o);
    let tapped = tokio::spawn(async move { answer_raw(addr, &body, true, false).await });
    // The tap passed its first compare and is parked at the viewer open.
    tokio::time::timeout(DEADLINE, arrived.notified())
        .await
        .expect("the tap reached the viewer open");
    beat_with(
        s.addr,
        SID,
        "claude",
        "unblocked",
        Some(TERM),
        now(),
        json!({}),
    )
    .await;
    release.notify_one();
    let (st, v) = tapped.await.unwrap();
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-dialog");
    assert_eq!(s.fake.key_count(), 0);
}
