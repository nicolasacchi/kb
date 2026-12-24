//! `GET /api/terms/{id}/conversation/tail` (TAILCORE) over the REAL router with
//! a FAKE unix runner that answers `list` and serves `fs_tail` by running the
//! runner's real reader (`kb_term::runner::tail`) against a synthetic
//! transcript on disk, so the whole path (binding, runner op, scrub,
//! interpretation, cache, wire) is exercised without a mount or a host.
//!
//! OMPTAIL: an omp session is served the same way. The fake hands back omp's
//! own JSONL (through the same reader: it ignores the harness and serves the
//! file this test wrote, so no omp path resolution is exercised here; that
//! is the runner's own test), and the daemon translates it.
//!
//! The gate matrix, the unbound/hint-only rows, the cache rules and the
//! no-persist/no-log rules are asserted here; the pure interpretation rules
//! live in `kb-core` (`view_snapshot`) and `conv_tail_cache`. Every payload
//! is synthetic: no real transcript text appears anywhere.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, GuestSection, KbConfig, KbSection, TerminalSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::reader_tokens;
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const TERM_ID: &str = "abcd1234";
const SID: &str = "0a1b2c3d-0000-4000-8000-000000000000";
const CWD: &str = "/work/proj";
const FIXTURE_TOKEN: &str = "test-token-fixture-deadbeef";
const BEAT_ORIGIN: &str = "http://localhost:4000";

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

async fn boot(
    socket: &std::path::Path,
    enabled: bool,
) -> (tempfile::TempDir, std::net::SocketAddr) {
    boot_with(socket, enabled, GuestSection::default()).await
}

async fn boot_with(
    socket: &std::path::Path,
    enabled: bool,
    guest: GuestSection,
) -> (tempfile::TempDir, std::net::SocketAddr) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
    let terminal = TerminalSection {
        enabled: enabled.then_some(true),
        runner_socket: Some(socket.to_path_buf()),
        ..Default::default()
    };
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
        guest,
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Serve `fs_tail` with the runner's real reader.
    Real,
    /// An old runner: the op is an unknown variant.
    OldRunner,
    /// The runner refuses with `not-found`.
    NotFound,
}

struct Fake {
    /// Every connection, whatever the op.
    conns: Arc<AtomicUsize>,
    reqs: Arc<Mutex<Vec<serde_json::Value>>>,
    mode: Arc<Mutex<Mode>>,
    /// How long `fs_tail` takes to answer (single-flight tests).
    delay_ms: Arc<AtomicUsize>,
    socket: std::path::PathBuf,
    projects: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl Fake {
    fn tail_requests(&self) -> Vec<serde_json::Value> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["op"] == "fs_tail")
            .cloned()
            .collect()
    }

    fn set_mode(&self, m: Mode) {
        *self.mode.lock().unwrap() = m;
    }

    fn transcript(&self) -> std::path::PathBuf {
        let dir = self.projects.join(kb_term::runner::tail::project_slug(CWD));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(format!("{SID}.jsonl"))
    }

    fn write(&self, body: &str) {
        std::fs::write(self.transcript(), body).unwrap();
    }

    fn append(&self, body: &str) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.transcript())
            .unwrap();
        f.write_all(body.as_bytes()).unwrap();
    }
}

fn list_reply() -> String {
    serde_json::json!({"status":"ok","data":[{
        "id": TERM_ID, "harness": "claude", "cwd": CWD, "started_unix": 1234567890,
        "resume_sid": null, "pane_pid": 4242, "cols": 120, "rows": 40,
        "bracket_paste_flag": true, "pane_dead": false, "exit_code": null, "grid_owner": null
    }]})
    .to_string()
}

fn spawn_fake() -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("runner.sock");
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let reqs: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mode = Arc::new(Mutex::new(Mode::Real));
    let delay_ms = Arc::new(AtomicUsize::new(0));
    let (c, r, m, d, p) = (
        conns.clone(),
        reqs.clone(),
        mode.clone(),
        delay_ms.clone(),
        projects.clone(),
    );
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => return,
            };
            c.fetch_add(1, Ordering::SeqCst);
            let (r, m, d, p) = (r.clone(), m.clone(), d.clone(), p.clone());
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap_or_default();
                r.lock().unwrap().push(v.clone());
                let reply = match v["op"].as_str().unwrap_or_default() {
                    "list" => list_reply(),
                    "fs_tail" => {
                        let ms = d.load(Ordering::SeqCst) as u64;
                        if ms > 0 {
                            tokio::time::sleep(Duration::from_millis(ms)).await;
                        }
                        let mode = *m.lock().unwrap();
                        match mode {
                            Mode::OldRunner => err_line(
                                "bad-request",
                                "bad request: unknown variant `fs_tail`, expected one of `list`, `launch`",
                            ),
                            Mode::NotFound => err_line("not-found", "no transcript for that session"),
                            Mode::Real => match serde_json::from_value::<kb_term::wire::Request>(v) {
                                Ok(kb_term::wire::Request::FsTail {
                                    session_id,
                                    cwd,
                                    from,
                                    inode,
                                    max_bytes,
                                    ..
                                }) => {
                                    let args = kb_term::runner::tail::TailArgs {
                                        session_id,
                                        cwd,
                                        from,
                                        inode,
                                        max_bytes,
                                    };
                                    match kb_term::runner::tail::fs_tail(&p, &args) {
                                        Ok(data) => serde_json::json!({"status":"ok","data":data})
                                            .to_string(),
                                        Err(e) => err_line(e.code(), &e.message()),
                                    }
                                }
                                _ => err_line("bad-request", "not an fs_tail"),
                            },
                        }
                    }
                    _ => err_line("not-found", "no script"),
                };
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    Fake {
        conns,
        reqs,
        mode,
        delay_ms,
        socket: sock,
        projects,
        _dir: dir,
    }
}

fn err_line(code: &str, message: &str) -> String {
    format!("{{\"status\":\"err\",\"code\":\"{code}\",\"message\":\"{message}\"}}")
}

// ---- synthetic transcript lines -------------------------------------------

fn uu(n: u32) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}

fn tid(n: u32) -> String {
    kb_core::sessions::view::turn_id_from_uuid(&uu(n))
}

fn user(n: u32, text: &str) -> String {
    format!(
        "{{\"type\":\"user\",\"uuid\":\"{}\",\"timestamp\":\"2026-05-27T08:00:{:02}Z\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n",
        uu(n),
        n % 60
    )
}

fn asst(n: u32, rid: &str, text: &str) -> String {
    format!(
        "{{\"type\":\"assistant\",\"uuid\":\"{}\",\"timestamp\":\"2026-05-27T08:00:{:02}Z\",\"message\":{{\"id\":\"{rid}\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]}}}}\n",
        uu(n),
        n % 60
    )
}

// ---- synthetic omp transcript lines (OMPTAIL) --------------------------------

/// The header omp writes first; the tail skips it.
fn omp_header() -> String {
    format!("{{\"type\":\"session\",\"version\":3,\"id\":\"{SID}\",\"cwd\":\"{CWD}\"}}\n")
}

/// One omp `message` entry: omp's own JSONL, chained by `id`/`parentId`.
fn omp_msg(n: u32, parent: Option<u32>, role: &str, text: &str) -> String {
    let parent = parent.map_or("null".to_string(), |p| format!("\"{p:08x}\""));
    format!(
        "{{\"type\":\"message\",\"id\":\"{n:08x}\",\"parentId\":{parent},\"timestamp\":\"2026-05-27T08:00:{:02}Z\",\"message\":{{\"role\":\"{role}\",\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]}}}}\n",
        n % 60
    )
}

/// The turn id of omp entry `n`: the first 12 hex digits of its line uuid,
/// which is the 8-hex entry id plus the second group of `SID`.
fn omp_tid(n: u32) -> String {
    format!("t-{n:08x}0000")
}

// ---- http helpers ----------------------------------------------------------

fn tail_url(addr: std::net::SocketAddr, query: &str) -> String {
    format!("http://{addr}/api/terms/{TERM_ID}/conversation/tail{query}")
}

fn get(addr: std::net::SocketAddr, query: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .get(tail_url(addr, query))
        .header("x-kb-intent", "terminal")
}

async fn get_json(addr: std::net::SocketAddr, query: &str) -> serde_json::Value {
    let resp = get(addr, query).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .unwrap()
            .to_str()
            .unwrap(),
        "no-store"
    );
    resp.json().await.unwrap()
}

async fn problem(resp: reqwest::Response) -> (u16, String) {
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    (status, v["type"].as_str().unwrap_or_default().to_string())
}

/// Prime the runner directory, then bind `sid` to the terminal with a beat
/// carrying the pane's pid (a VERIFIED claim).
async fn bind(addr: std::net::SocketAddr, sid: &str, harness: &str, pid: i64, with_term: bool) {
    let client = reqwest::Client::new();
    let list = client
        .get(format!("http://{addr}/api/terms"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(list.status().as_u16(), 200);
    let mut body = serde_json::json!({
        "v": 1, "session_id": sid, "harness": harness, "event": "start",
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": CWD, "pid": pid, "detail": {},
    });
    if with_term {
        body["term"] = serde_json::Value::String(TERM_ID.to_string());
    }
    let resp = client
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", BEAT_ORIGIN)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "{:?}", resp.text().await);
}

async fn bound_stack() -> (Fake, tempfile::TempDir, std::net::SocketAddr) {
    let fake = spawn_fake();
    let (tmp, addr) = boot(&fake.socket, true).await;
    bind(addr, SID, "claude", 4242, true).await;
    (fake, tmp, addr)
}

fn turn_ids(v: &serde_json::Value) -> Vec<(String, bool, bool)> {
    v["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["id"].as_str().unwrap().to_string(),
                t["provisional"].as_bool().unwrap(),
                t["stable"].as_bool().unwrap(),
            )
        })
        .collect()
}

async fn past_the_read_interval() {
    tokio::time::sleep(Duration::from_millis(1150)).await;
}

/// What a client holds after the answer `v`, given what it held before.
fn accumulate(held: &mut Vec<serde_json::Value>, v: &serde_json::Value) {
    let turns = v["turns"].as_array().unwrap();
    if v["unchanged"] == true {
        assert!(turns.is_empty(), "nothing is sent twice: {v}");
        return;
    }
    if v["delta"] == true {
        held.retain(|t| t["provisional"] == false);
    } else {
        held.clear();
    }
    held.extend(turns.iter().cloned());
}

// ---- the gate ----------------------------------------------------------------

#[tokio::test]
async fn the_tier_off_is_a_bodiless_404_and_never_dials_the_runner() {
    let fake = spawn_fake();
    let (_tmp, addr) = boot(&fake.socket, false).await;
    for with_intent in [false, true] {
        let mut req = reqwest::Client::new().get(tail_url(addr, ""));
        if with_intent {
            req = req.header("x-kb-intent", "terminal");
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 404);
        assert!(resp.headers().get("content-type").is_none());
        assert!(resp.text().await.unwrap().is_empty(), "bodiless");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn every_gate_refusal_row_is_refused_and_never_dials_the_runner() {
    let (fake, _tmp, addr) = bound_stack().await;
    let before = fake.conns.load(Ordering::SeqCst);
    let c = reqwest::Client::new();
    let own = format!("http://{addr}");
    let url = tail_url(addr, "");

    // No intent header, with and without an Origin: loopback gets no bypass.
    for origin in [None, Some(own.clone())] {
        let mut req = c.get(&url);
        if let Some(o) = origin {
            req = req.header("Origin", o);
        }
        let (s, t) = problem(req.send().await.unwrap()).await;
        assert_eq!(s, 403);
        assert!(t.contains("terminal-intent-required"), "{t}");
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
            let (s, t) = problem(req.send().await.unwrap()).await;
            assert_eq!(s, 403, "{site}");
            assert!(t.contains("terminal-origin-refused"), "{site}: {t}");
        }
    }
    // A present wrong Origin (an artifact origin, a foreign one).
    for origin in ["http://x.artifacts.localhost", "https://evil.example"] {
        let resp = c
            .get(&url)
            .header("x-kb-intent", "terminal")
            .header("Origin", origin)
            .send()
            .await
            .unwrap();
        let (s, t) = problem(resp).await;
        assert_eq!(s, 403, "{origin}");
        assert!(t.contains("terminal-origin-refused"), "{origin}: {t}");
    }
    // A token caller is refused even with every other row satisfied.
    let resp = c
        .get(&url)
        .header("x-kb-intent", "terminal")
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .send()
        .await
        .unwrap();
    let (s, t) = problem(resp).await;
    assert_eq!(s, 403);
    assert!(t.contains("terminal-token-refused"), "{t}");

    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        before,
        "a refused request must never dial the runner"
    );
    assert!(fake.tail_requests().is_empty());
}

#[tokio::test]
async fn a_malformed_request_is_a_400_and_never_dials_the_runner() {
    let (fake, _tmp, addr) = bound_stack().await;
    let before = fake.conns.load(Ordering::SeqCst);
    let c = reqwest::Client::new();
    let bad_id = format!("http://{addr}/api/terms/BAD_ID/conversation/tail");
    let resp = c
        .get(&bad_id)
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    // The raw and scrub variants of the live lane do NOT exist here: every
    // unknown parameter is a 400, and so is a malformed known one.
    for q in [
        "?raw=1",
        "?raw",
        "?scrub=0",
        "?scrub=paths",
        "?x=1",
        "?after=nope",
        "?after=t-0123456789AB",
        "?after=t-0123456789abc",
        "?after=../../etc/passwd",
        "?from=abc",
        "?from=-1",
        "?after=t-0123456789ab&raw=1",
    ] {
        let resp = get(addr, q).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{q}");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), before);
}

// ---- binding -------------------------------------------------------------------

#[tokio::test]
async fn an_unbound_terminal_answers_unbound_and_never_reads_the_runner() {
    let fake = spawn_fake();
    let (_tmp, addr) = boot(&fake.socket, true).await;
    fake.write(&user(1, "q"));
    let v = get_json(addr, "").await;
    assert_eq!(v["schema"], "kb-conv-tail/1");
    assert_eq!(v["available"], false);
    assert_eq!(v["reason"], "unbound");
    assert!(v["turns"].as_array().unwrap().is_empty());
    assert!(fake.tail_requests().is_empty());
}

#[tokio::test]
async fn a_hint_only_or_unverified_session_is_unbound() {
    let fake = spawn_fake();
    let (_tmp, addr) = boot(&fake.socket, true).await;
    fake.write(&user(1, "q"));
    // A live session whose cwd matches the terminal's, but its beat carries
    // no `term` claim: that is exactly what a `session_hint` is made from.
    bind(addr, SID, "claude", 4242, false).await;
    assert_eq!(get_json(addr, "").await["reason"], "unbound", "hint only");
    // A claim whose pid is NOT the pane's is dropped by the verification.
    bind(
        addr,
        "ffffffff-0000-4000-8000-000000000000",
        "claude",
        9999,
        true,
    )
    .await;
    assert_eq!(
        get_json(addr, "").await["reason"],
        "unbound",
        "unverified claim"
    );
    assert!(fake.tail_requests().is_empty(), "never guessed a session");
}

#[tokio::test]
async fn a_bound_session_of_another_harness_is_unsupported() {
    let fake = spawn_fake();
    let (_tmp, addr) = boot(&fake.socket, true).await;
    // Claude and omp are served (OMPTAIL); codex is not.
    bind(addr, SID, "codex", 4242, true).await;
    let v = get_json(addr, "").await;
    assert_eq!(v["available"], false);
    assert_eq!(v["reason"], "unsupported-harness");
    assert!(fake.tail_requests().is_empty());
}

// ---- the tail ------------------------------------------------------------------

#[tokio::test]
async fn the_open_turn_is_provisional_and_closes_with_the_same_id() {
    let (fake, _tmp, addr) = bound_stack().await;
    fake.write(&format!(
        "{}{}",
        user(1, "first question"),
        asst(2, "m1", "an answer so far")
    ));
    let v = get_json(addr, "").await;
    assert_eq!(v["available"], true);
    assert_eq!(v["schema"], "kb-conv-tail/1");
    assert_eq!(v["session_id"], SID);
    assert_eq!(v["gap"], false);
    assert!(v["as_of_unix"].as_i64().unwrap() > 1_700_000_000);
    assert_eq!(
        turn_ids(&v),
        vec![(tid(1), false, true), (tid(2), true, true)],
        "{v}"
    );
    let size = v["size"].as_u64().unwrap();
    assert_eq!(v["next_from"].as_u64().unwrap(), size);
    // The turn text is the same Turn JSON /view emits.
    assert_eq!(v["turns"][1]["role"], "assistant");
    assert_eq!(v["turns"][1]["items"][0]["item"], "Prose");

    // The turn closes: the next human record arrives.
    past_the_read_interval().await;
    fake.append(&user(3, "next question"));
    let v = get_json(addr, "").await;
    assert_eq!(
        turn_ids(&v),
        vec![
            (tid(1), false, true),
            (tid(2), false, true),
            (tid(3), false, true)
        ],
        "same id, no longer provisional: {v}"
    );
}

#[tokio::test]
async fn after_names_the_capture_and_a_gap_is_never_papered_over() {
    let (fake, _tmp, addr) = bound_stack().await;
    fake.write(&format!(
        "{}{}{}{}",
        user(1, "q1"),
        asst(2, "m1", "a1"),
        user(3, "q2"),
        asst(4, "m2", "a2 so far")
    ));
    let v = get_json(addr, &format!("?after={}", tid(2))).await;
    assert_eq!(v["gap"], false);
    assert_eq!(
        turn_ids(&v).iter().map(|t| t.0.clone()).collect::<Vec<_>>(),
        vec![tid(3), tid(4)],
        "strictly after the capture's newest turn"
    );
    // An id the transcript never had: gap, and only real turns.
    let v = get_json(addr, "?after=t-deadbeefdead").await;
    assert_eq!(v["gap"], true);
    assert_eq!(v["turns"].as_array().unwrap().len(), 4);
    assert!(v["capture_newest_turn_id"].is_null());
}

#[tokio::test]
async fn a_secret_in_a_prompt_is_redacted_before_it_leaves_the_daemon() {
    let (fake, _tmp, addr) = bound_stack().await;
    let secret = "sk-ant-api03-SyntheticTailSecretAAAAAAAAAAAAAAAA-TESTONLY";
    fake.write(&format!(
        "{}{}",
        user(1, &format!("use this key {secret} please")),
        asst(2, "m1", &format!("I will not echo {secret}"))
    ));
    let resp = get(addr, "").send().await.unwrap();
    let body = resp.text().await.unwrap();
    assert!(!body.contains(secret), "{body}");
    assert!(!body.contains("SyntheticTailSecret"), "{body}");
    assert!(body.contains("redacted"));
    // The non-secret text is kept: the tail is NOT the paths/entropy floor.
    assert!(body.contains("use this key"));
}

#[tokio::test]
async fn closed_tail_turns_equal_the_view_full_turns_for_the_same_bytes() {
    let (fake, _tmp, addr) = bound_stack().await;
    let part1 = format!("{}{}", user(1, "a question"), asst(2, "m1", "an answer"));
    let part2 = format!("{}{}", user(3, "another"), asst(4, "m2", "the end"));
    fake.write(&part1);
    let _ = get_json(addr, "").await;
    past_the_read_interval().await;
    fake.append(&part2);
    let v = get_json(addr, "").await;

    let whole = kb_core::sessions::view::session_view(
        &format!("{part1}{part2}"),
        &kb_core::sessions::view::TailBlocks::default(),
        &kb_core::sessions::view::ViewOptions::default(),
    );
    let tail: Vec<(String, String, serde_json::Value)> = v["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["id"].as_str().unwrap().to_string(),
                t["role"].to_string(),
                t["items"].clone(),
            )
        })
        .collect();
    let full: Vec<(String, String, serde_json::Value)> = whole
        .turns
        .iter()
        .map(|t| {
            let j = serde_json::to_value(t).unwrap();
            (t.id.clone(), j["role"].to_string(), j["items"].clone())
        })
        .collect();
    assert_eq!(tail, full, "tail turns == view_full turns, ids and items");
}

// ---- an omp session (OMPTAIL) -----------------------------------------------------

async fn omp_stack() -> (Fake, tempfile::TempDir, std::net::SocketAddr) {
    let fake = spawn_fake();
    let (tmp, addr) = boot(&fake.socket, true).await;
    bind(addr, SID, "omp", 4242, true).await;
    (fake, tmp, addr)
}

#[tokio::test]
async fn an_omp_session_answers_translated_turns_with_stable_ids_then_only_the_delta() {
    let (fake, _tmp, addr) = omp_stack().await;
    fake.write(&format!(
        "{}{}{}",
        omp_header(),
        omp_msg(1, None, "user", "first question"),
        omp_msg(2, Some(1), "assistant", "an answer so far")
    ));
    let v = get_json(addr, "").await;
    assert_eq!(v["available"], true, "{v}");
    assert_eq!(v["schema"], "kb-conv-tail/1");
    assert_eq!(v["session_id"], SID);
    assert_eq!(v["gap"], false);
    assert_eq!(
        turn_ids(&v),
        vec![(omp_tid(1), false, true), (omp_tid(2), true, true)],
        "{v}"
    );
    // The translated lines are ordinary /view turns.
    assert_eq!(v["turns"][1]["role"], "assistant");
    assert_eq!(v["turns"][1]["items"][0]["item"], "Prose");
    assert!(v.to_string().contains("an answer so far"));
    let reqs = fake.tail_requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0]["harness"], "omp");
    assert!(reqs[0].get("from").is_none(), "the first read is a window");
    let next_from = v["next_from"].clone();

    // The next human entry arrives: a delta from the offset, and with the
    // capture's newest turn named, only the turn that follows it.
    past_the_read_interval().await;
    fake.append(&omp_msg(3, Some(2), "user", "next question"));
    let v = get_json(addr, &format!("?after={}", omp_tid(2))).await;
    assert_eq!(v["gap"], false, "{v}");
    assert_eq!(
        turn_ids(&v),
        vec![(omp_tid(3), false, true)],
        "only the turn after the capture's newest: {v}"
    );
    let reqs = fake.tail_requests();
    assert_eq!(reqs.len(), 2, "a delta, not a second window");
    assert_eq!(reqs[1]["harness"], "omp");
    assert_eq!(reqs[1]["from"], next_from);
    assert!(reqs[1].get("max_bytes").is_none());
}

#[tokio::test]
async fn an_omp_branch_switch_in_the_appended_bytes_rereads_once_and_still_answers() {
    let (fake, _tmp, addr) = omp_stack().await;
    fake.write(&format!(
        "{}{}{}{}{}",
        omp_header(),
        omp_msg(1, None, "user", "q1"),
        omp_msg(2, Some(1), "assistant", "a1"),
        omp_msg(3, Some(2), "user", "a dead end"),
        omp_msg(4, Some(3), "assistant", "abandoned")
    ));
    let v = get_json(addr, "").await;
    assert_eq!(
        turn_ids(&v),
        vec![
            (omp_tid(1), false, true),
            (omp_tid(2), false, true),
            (omp_tid(3), false, true),
            (omp_tid(4), true, true)
        ],
        "{v}"
    );

    // A rewind to entry 2: the new entries hang off it, not off the leaf.
    past_the_read_interval().await;
    fake.append(&format!(
        "{}{}",
        omp_msg(5, Some(2), "user", "another way"),
        omp_msg(6, Some(5), "assistant", "a new answer")
    ));
    let v = get_json(addr, "").await;
    assert_eq!(v["available"], true, "{v}");
    assert_eq!(v["gap"], false);
    assert_eq!(
        turn_ids(&v),
        vec![
            (omp_tid(1), false, true),
            (omp_tid(2), false, true),
            (omp_tid(5), false, true),
            (omp_tid(6), true, true)
        ],
        "the abandoned branch is gone: {v}"
    );
    assert!(!v.to_string().contains("a dead end"), "{v}");
    let reqs = fake.tail_requests();
    assert_eq!(reqs.len(), 3, "a window, a delta, then ONE fresh window");
    assert!(reqs[1].get("from").is_some());
    assert!(reqs[2].get("from").is_none());

    // The new branch then extends by ordinary deltas.
    past_the_read_interval().await;
    fake.append(&omp_msg(7, Some(6), "user", "thanks"));
    let v = get_json(addr, &format!("?after={}", omp_tid(6))).await;
    assert_eq!(turn_ids(&v), vec![(omp_tid(7), false, true)], "{v}");
    let reqs = fake.tail_requests();
    assert_eq!(reqs.len(), 4);
    assert!(reqs[3].get("from").is_some(), "a delta again");
}

// ---- the words in progress (LIVEWORDS) ---------------------------------------------

/// What the omp extension posts; the answer's `watched`.
async fn report(addr: std::net::SocketAddr, body: serde_json::Value) -> bool {
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/writing"))
        .header("Origin", BEAT_ORIGIN)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    v["watched"].as_bool().unwrap()
}

/// omp's own start time of the message the tests write.
const BEGAN_MS: i64 = 1_700_000_000_000;

fn words(text: &str) -> serde_json::Value {
    serde_json::json!({
        "v": 1, "session_id": SID, "phase": "writing", "began_ms": BEGAN_MS, "age_ms": 24_000,
        "blocks": [
            {"kind": "thinking", "text": "let me see", "ended": true},
            {"kind": "text", "text": text, "ended": false}
        ],
    })
}

fn phase(phase: &str) -> serde_json::Value {
    serde_json::json!({"v": 1, "session_id": SID, "phase": phase})
}

async fn omp_with_a_question() -> (Fake, tempfile::TempDir, std::net::SocketAddr) {
    let (fake, tmp, addr) = omp_stack().await;
    let q = omp_msg(1, None, "user", "first question");
    fake.write(&format!("{}{q}", omp_header()));
    (fake, tmp, addr)
}

#[tokio::test]
async fn words_are_taken_while_somebody_looks_and_end_with_the_message() {
    let (_fake, _tmp, addr) = omp_with_a_question().await;
    assert!(!report(addr, phase("asking")).await, "nobody looks yet");
    assert!(!report(addr, words("early words ")).await);
    let v = get_json(addr, "").await;
    assert!(v.get("writing").is_none(), "it was not kept: {v}");

    assert!(report(addr, phase("asking")).await, "a poll is a look");
    assert!(report(addr, words("The answer is fort")).await);
    let v = get_json(addr, "").await;
    let w = &v["writing"];
    assert!(w["secs"].as_u64().unwrap() >= 24, "{v}");
    assert_eq!(w["blocks"][0]["kind"], "thinking");
    assert_eq!(w["blocks"][0]["text"], "let me see");
    assert_eq!(w["blocks"][1]["text"], "The answer is ", "the last word");
    assert!(w.get("cut").is_none());

    // A poll that says no turn changed says it with the words.
    let cursor = v["cursor"].as_str().unwrap().to_string();
    assert!(report(addr, words("The answer is forty two")).await);
    let v = get_json(addr, &format!("?cursor={cursor}")).await;
    assert_eq!(v["unchanged"], true, "{v}");
    assert_eq!(v["writing"]["blocks"][1]["text"], "The answer is forty ");

    assert!(report(addr, phase("ended")).await);
    let v = get_json(addr, "").await;
    assert!(v.get("writing").is_none(), "{v}");
}

#[tokio::test]
async fn a_secret_cut_in_two_never_leaves_the_daemon() {
    let (_fake, _tmp, addr) = omp_with_a_question().await;
    let _ = get_json(addr, "").await;
    let secret = "sk-SyntheticWordsSecretAAAAAAAAAAAA";
    let full = format!("use {secret} now ");
    for cut in ["use sk-Synth".len(), 4 + secret.len(), full.len()] {
        assert!(report(addr, words(&full[..cut])).await);
        let body = get(addr, "").send().await.unwrap().text().await.unwrap();
        assert!(body.contains("\"writing\""), "{body}");
        assert!(!body.contains("sk-Synth"), "at {cut}: {body}");
    }
    let v = get_json(addr, "").await;
    let shown = v["writing"]["blocks"][1]["text"].as_str().unwrap();
    assert_eq!(shown, "use [redacted:api-key] now ");
}

#[tokio::test]
async fn a_finished_message_is_answered_once_as_a_turn_and_never_beside_its_words() {
    let (fake, _tmp, addr) = omp_with_a_question().await;
    let _ = get_json(addr, "").await;
    assert!(report(addr, words("forty two ")).await);
    // omp wrote the message; the extension's last word is still on its way.
    past_the_read_interval().await;
    let entry = omp_msg(2, Some(1), "assistant", "forty two").replace(
        "\"role\":\"assistant\"",
        &format!("\"role\":\"assistant\",\"timestamp\":{BEGAN_MS}"),
    );
    fake.append(&entry);
    let v = get_json(addr, "").await;
    assert_eq!(turn_ids(&v).len(), 2, "{v}");
    assert_eq!(v["turns"][1]["items"][0]["text"], "forty two");
    assert!(v.get("writing").is_none(), "no second copy: {v}");
}

#[tokio::test]
async fn the_first_answer_has_words_before_there_is_a_transcript() {
    let (fake, _tmp, addr) = omp_stack().await;
    fake.set_mode(Mode::NotFound);
    assert_eq!(get_json(addr, "").await["reason"], "not-found");
    assert!(report(addr, words("hello there ")).await);
    let v = get_json(addr, "").await;
    assert_eq!(v["available"], false);
    assert_eq!(v["writing"]["blocks"][1]["text"], "hello there ", "{v}");
}

#[tokio::test]
async fn a_beat_that_ends_the_turn_drops_the_words() {
    let (_fake, _tmp, addr) = omp_with_a_question().await;
    let _ = get_json(addr, "").await;
    assert!(report(addr, words("forty two ")).await);
    let beat = serde_json::json!({
        "v": 1, "session_id": SID, "harness": "omp", "event": "turn_end",
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": CWD, "pid": 4242, "term": TERM_ID, "detail": {},
    });
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", BEAT_ORIGIN)
        .json(&beat)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v = get_json(addr, "").await;
    assert_eq!(v["available"], true, "still bound: {v}");
    assert!(v.get("writing").is_none(), "{v}");
}

#[tokio::test]
async fn only_a_verified_omp_session_is_ever_watched() {
    // Claude, bound and looked at.
    let (fake, _tmp, addr) = bound_stack().await;
    fake.write(&user(1, "q"));
    let _ = get_json(addr, "").await;
    assert!(!report(addr, words("x ")).await);
    // omp, whose claim is not the pane's process.
    let fake = spawn_fake();
    let (_tmp, addr) = boot(&fake.socket, true).await;
    bind(addr, SID, "omp", 777, true).await;
    let _ = get_json(addr, "").await;
    assert!(!report(addr, words("x ")).await);
    // Terminals switched off.
    let (_tmp, addr) = boot(&fake.socket, false).await;
    assert!(!report(addr, words("x ")).await);
    // A body that is none is refused, not a crash.
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/writing"))
        .header("Origin", BEAT_ORIGIN)
        .json(&serde_json::json!({"phase": "other"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
}

/// The body of a guest's `GET path`, status line included.
async fn guest_get(addr: std::net::SocketAddr, path: &str, key: &str) -> String {
    use tokio::io::AsyncReadExt;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: guest.example.com\r\nAuthorization: Bearer {key}\r\nConnection: close\r\n\r\n"
    );
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
    String::from_utf8_lossy(&buf).into_owned()
}

// invariant:11 the words in progress are the operator's alone
#[tokio::test]
async fn neither_a_guest_nor_live_status_gets_the_words() {
    const WORDS: &str = "unfinished-words-3f19 ";
    let fake = spawn_fake();
    let keys = tempfile::tempdir().unwrap();
    let guest = GuestSection {
        enabled: true,
        hostname: "guest.example.com".into(),
        corpora: vec!["smoke".into()],
        tokens_dir: keys.path().to_string_lossy().into_owned(),
        session_roots: vec![CWD.into()],
        ..Default::default()
    };
    let now = chrono::Utc::now().timestamp();
    let (key, record) = reader_tokens::issue_with_sessions(
        &reader_tokens::GUEST,
        "follower",
        vec!["smoke".to_string()],
        now,
        now + 86_400,
        false,
        true,
    )
    .unwrap();
    reader_tokens::write_record(keys.path(), &record).unwrap();
    let (_tmp, addr) = boot_with(&fake.socket, true, guest).await;
    bind(addr, SID, "omp", 4242, true).await;
    fake.write(&format!(
        "{}{}{}",
        omp_header(),
        omp_msg(1, None, "user", "first question"),
        omp_msg(2, Some(1), "assistant", "a finished answer")
    ));
    let path = format!("/g/v1/sessions/{SID}");

    let r = guest_get(addr, &path, &key).await;
    assert!(r.contains("a finished answer"), "the guest reads: {r}");
    assert!(
        !report(addr, phase("asking")).await,
        "a guest is nobody who looks"
    );

    let _ = get_json(addr, "").await;
    assert!(report(addr, words(WORDS)).await);
    let v = get_json(addr, "").await;
    assert!(v.to_string().contains(WORDS), "the operator does: {v}");
    let r = guest_get(addr, &path, &key).await;
    assert!(r.contains("a finished answer"), "{r}");
    assert!(!r.contains(WORDS.trim()), "{r}");
    let live = reqwest::get(format!("http://{addr}/api/sessions/live-status"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(live.contains(SID), "{live}");
    assert!(!live.contains(WORDS.trim()), "{live}");
}

// ---- version skew and failures --------------------------------------------------

#[tokio::test]
async fn an_old_runner_is_a_200_tail_unavailable_never_a_5xx() {
    let (fake, _tmp, addr) = bound_stack().await;
    fake.write(&user(1, "q"));
    fake.set_mode(Mode::OldRunner);
    let v = get_json(addr, "").await;
    assert_eq!(v["available"], false);
    assert_eq!(v["reason"], "tail-unavailable");
    assert_eq!(v["session_id"], SID);
    assert!(v["turns"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_missing_transcript_is_not_found_and_a_dead_runner_is_tail_unavailable() {
    let (fake, _tmp, addr) = bound_stack().await;
    fake.set_mode(Mode::NotFound);
    assert_eq!(get_json(addr, "").await["reason"], "not-found");

    // The runner goes away entirely.
    let fake2 = spawn_fake();
    let (_tmp2, addr2) = boot(&fake2.socket, true).await;
    bind(addr2, SID, "claude", 4242, true).await;
    std::fs::remove_file(&fake2.socket).unwrap();
    let resp = tokio::time::timeout(Duration::from_secs(20), get(addr2, "").send())
        .await
        .expect("must answer, not hang")
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["reason"], "tail-unavailable");
}

// ---- the cache -------------------------------------------------------------------

#[tokio::test]
async fn a_second_poll_inside_a_second_is_served_from_the_cache_whatever_from_says() {
    let (fake, _tmp, addr) = bound_stack().await;
    fake.write(&format!("{}{}", user(1, "q"), asst(2, "m1", "a")));
    let a = get_json(addr, "").await;
    assert_eq!(fake.tail_requests().len(), 1);
    // A lost response or a second tab: a stale `from`, and a wild one.
    for q in ["?from=0", "?from=999999999"] {
        let b = get_json(addr, q).await;
        assert_eq!(b["turns"], a["turns"]);
        assert_eq!(b["next_from"], a["next_from"], "from is advisory");
    }
    assert_eq!(
        fake.tail_requests().len(),
        1,
        "at most one runner read per second per terminal"
    );
}

#[tokio::test]
async fn two_concurrent_polls_share_one_runner_read() {
    let (fake, _tmp, addr) = bound_stack().await;
    fake.write(&user(1, "q"));
    fake.delay_ms.store(400, Ordering::SeqCst);
    let (a, b) = tokio::join!(get(addr, "").send(), get(addr, "").send());
    let (a, b): (serde_json::Value, serde_json::Value) = (
        a.unwrap().json().await.unwrap(),
        b.unwrap().json().await.unwrap(),
    );
    assert_eq!(a["turns"], b["turns"]);
    assert_eq!(fake.tail_requests().len(), 1, "single-flight per terminal");
}

#[tokio::test]
async fn an_idle_poll_is_a_delta_read_from_the_last_offset_answered_from_the_cache() {
    let (fake, _tmp, addr) = bound_stack().await;
    fake.write(&format!("{}{}", user(1, "q"), asst(2, "m1", "a")));
    let a = get_json(addr, "").await;
    past_the_read_interval().await;
    let b = get_json(addr, "").await;
    let reqs = fake.tail_requests();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[0].get("from").is_none(), "the first read is a window");
    assert_eq!(
        reqs[1]["from"], a["next_from"],
        "then a delta from the offset"
    );
    assert!(reqs[1].get("max_bytes").is_none());
    assert_eq!(b["turns"], a["turns"], "no new bytes, same turns");
    assert_eq!(b["next_from"], a["next_from"]);
}

#[tokio::test]
async fn a_cursor_is_answered_with_what_follows_it_and_a_lost_window_with_everything() {
    let (fake, _tmp, addr) = bound_stack().await;
    fake.write(&format!("{}{}", user(1, "q"), asst(2, "m1", "so far")));
    let a = get_json(addr, "").await;
    assert!(a.get("unchanged").is_none() && a.get("delta").is_none());
    let mut held = Vec::new();
    accumulate(&mut held, &a);
    let first = a["cursor"].as_str().unwrap().to_string();

    // No new bytes: no turn is sent.
    let b = get_json(addr, &format!("?cursor={first}")).await;
    assert_eq!(b["unchanged"], true, "{b}");
    assert_eq!(b["turns"], serde_json::json!([]));
    assert_eq!(b["cursor"], a["cursor"]);
    assert_eq!(b["next_from"], a["next_from"]);

    // The open turn closes and two more follow: only those three are sent.
    past_the_read_interval().await;
    fake.append(&format!("{}{}", user(3, "q2"), asst(4, "m2", "a2 so far")));
    let c = get_json(addr, &format!("?cursor={first}")).await;
    assert_eq!(c["delta"], true, "{c}");
    assert_eq!(
        turn_ids(&c),
        vec![
            (tid(2), false, true),
            (tid(3), false, true),
            (tid(4), true, true)
        ],
        "{c}"
    );
    accumulate(&mut held, &c);
    // A caller without a cursor gets the whole answer, and it is what the
    // first one put together.
    let whole = get_json(addr, "").await;
    assert_eq!(serde_json::Value::Array(held), whole["turns"]);
    assert_eq!(whole["cursor"], c["cursor"]);
    let second = c["cursor"].as_str().unwrap().to_string();

    // A capture landed: another `after` starts over whatever the cursor says.
    let d = get_json(addr, &format!("?after={}&cursor={second}", tid(3))).await;
    assert!(d.get("delta").is_none() && d.get("unchanged").is_none());
    assert_eq!(turn_ids(&d), vec![(tid(4), true, true)], "{d}");

    // Another daemon process over the same transcript.
    let (_tmp2, addr2) = boot(&fake.socket, true).await;
    bind(addr2, SID, "claude", 4242, true).await;
    let e = get_json(addr2, &format!("?cursor={second}")).await;
    assert!(e.get("delta").is_none() && e.get("unchanged").is_none());
    assert_eq!(e["turns"], whole["turns"]);

    // The transcript is rewritten.
    past_the_read_interval().await;
    fake.write(&user(7, "after compaction"));
    let f = get_json(addr, &format!("?cursor={second}")).await;
    assert!(f.get("delta").is_none() && f.get("unchanged").is_none());
    assert_eq!(turn_ids(&f), vec![(tid(7), false, true)], "{f}");

    // A cursor nobody wrote is not an error.
    let g = get_json(addr, "?cursor=nonsense").await;
    assert_eq!(g["turns"], f["turns"]);
}

#[tokio::test]
async fn a_rewritten_transcript_restarts_the_tail() {
    let (fake, _tmp, addr) = bound_stack().await;
    fake.write(&format!(
        "{}{}{}{}",
        user(1, "q1"),
        asst(2, "m1", "a1"),
        user(3, "q2"),
        asst(4, "m2", "a2")
    ));
    let a = get_json(addr, "").await;
    assert_eq!(a["turns"].as_array().unwrap().len(), 4);
    past_the_read_interval().await;
    // Compaction rewrites the file shorter.
    fake.write(&format!(
        "{}{}",
        user(7, "after compaction"),
        asst(8, "m9", "fresh")
    ));
    let b = get_json(addr, "").await;
    assert_eq!(
        turn_ids(&b),
        vec![(tid(7), false, true), (tid(8), true, true)],
        "the old carry was discarded: {b}"
    );
}

// ---- no persistence, no events, no logs ---------------------------------------------

/// The part of a source file before its `#[cfg(test)]` module.
fn non_test(src: &str) -> &str {
    src.split("#[cfg(test)]").next().unwrap()
}

#[test]
fn the_tail_modules_write_no_file_and_emit_no_event() {
    for (name, src) in [
        ("conv_tail.rs", include_str!("../src/terminal/conv_tail.rs")),
        (
            "conv_tail_cache.rs",
            include_str!("../src/terminal/conv_tail_cache.rs"),
        ),
        (
            "conv_tail_words.rs",
            include_str!("../src/terminal/conv_tail_words.rs"),
        ),
    ] {
        let code = non_test(src);
        for needle in [
            "std::fs",
            "tokio::fs",
            "File::",
            "OpenOptions",
            ".emit(",
            "events::",
            "event_bus",
            "publish(",
            "broadcast",
            "sqlite",
            "rusqlite",
            "storage",
            "println!",
            "eprintln!",
            "tracing::info!",
            "tracing::warn!",
            "tracing::error!",
        ] {
            // The module docs say "no file, no event"; only code is scanned.
            let code_only: String = code
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                !code_only.contains(needle),
                "{name} must not use `{needle}`"
            );
        }
    }
}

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
async fn no_transcript_text_reaches_the_tracing_output() {
    let capture = CaptureWriter {
        buf: Arc::new(Mutex::new(Vec::new())),
    };
    tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .without_time()
        .try_init()
        .expect("the capture subscriber must install in the test process");
    tracing::info!("capture-test-marker");

    const SENTINEL: &str = "synthetic-tail-sentinel-7d41";
    let (fake, _tmp, addr) = bound_stack().await;
    fake.write(&format!(
        "{}{}",
        user(1, &format!("a prompt with {SENTINEL} in it")),
        asst(2, "m1", &format!("an answer with {SENTINEL} too"))
    ));
    let v = get_json(addr, "").await;
    assert!(
        v.to_string().contains(SENTINEL),
        "the tail does carry the text"
    );
    // The words in progress, taken and answered.
    let (_omp, _tmp2, omp_addr) = omp_with_a_question().await;
    let _ = get_json(omp_addr, "").await;
    let half = words(&format!("half of {SENTINEL} so far "));
    assert!(report(omp_addr, half).await);
    let w = get_json(omp_addr, "").await;
    assert!(w["writing"].to_string().contains(SENTINEL), "{w}");
    // An error path too: an old runner and a missing transcript.
    past_the_read_interval().await;
    fake.set_mode(Mode::NotFound);
    let _ = get_json(addr, "").await;

    let logged = String::from_utf8_lossy(&capture.buf.lock().unwrap()).into_owned();
    assert!(logged.contains("capture-test-marker"), "the capture works");
    assert!(
        logged.contains("conversation tail polled"),
        "the audit line is emitted: {logged}"
    );
    assert!(
        !logged.contains(SENTINEL),
        "no transcript text in logs: {logged}"
    );
    assert!(!logged.contains("a prompt with"), "{logged}");
}
