//! GSESS - a guest key may follow the sessions in progress, through the REAL
//! router. `GET /g/v1/sessions` and `GET /g/v1/sessions/{id}`.
//!
//! The sessions are made the way the daemon learns them: a beat to
//! `/api/sessions/beat` (the live row, which carries the working directory) and
//! a landed capture (a transcript file plus a `sessions` row). Projects are
//! `alpha` and `beta`; every path is invented. Each test names the property it
//! pins.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, GuestSection, KbConfig, KbSection, ServerSection, UiSection,
};
use kb_core::guest::acts::{ActKind, ActsLedger, NewAct, Via};
use kb_core::paths::KbPaths;
use kb_core::reader_tokens;
use kb_core::storage::sqlite::{Db, SessionRow};
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::PathBuf;

const GUEST_HOST: &str = "guest.example.com";
const BEAT_ORIGIN: &str = "http://localhost:4000";
/// Matches the api-key rule of the secrets scrub.
const SECRET: &str = "sk-EXAMPLEEXAMPLEEXAMPLEEXAMPLE";
const ROOTS: [&str; 2] = ["/home/op/alpha", "/home/op/beta"];

struct Fx {
    tmp: tempfile::TempDir,
    addr: SocketAddr,
    paths: KbPaths,
    /// A key with the sessions flag.
    with: String,
    with_id: String,
    /// A key without it.
    without: String,
}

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

async fn boot(roots: &[&str], docs_per_day: u32) -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let corpus = root.join("corpus");
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::write(
        corpus.join("doc.html"),
        "<html><head><title>Plain Doc</title></head><body><p>hello</p></body></html>",
    )
    .unwrap();
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(corpus));
    let tokens_dir = root.join("guest-tokens-fixture");
    let guest = GuestSection {
        enabled: true,
        hostname: GUEST_HOST.to_string(),
        corpora: vec!["smoke".into()],
        tokens_dir: tokens_dir.to_string_lossy().into_owned(),
        rate_per_minute: 1000,
        fail_per_minute: 1000,
        max_read_bytes: 65_536,
        docs_per_day,
        session_roots: roots.iter().map(|r| r.to_string()).collect(),
        ..Default::default()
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
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(&root, daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), "operator-bearer-fixture-0123456789").unwrap();
    let now = chrono::Utc::now().timestamp();
    let kbs = vec!["smoke".to_string()];
    let (with, with_rec) = reader_tokens::issue_with_sessions(
        &reader_tokens::GUEST,
        "follower",
        kbs.clone(),
        now,
        now + 86_400,
        false,
        true,
    )
    .unwrap();
    let (without, without_rec) = reader_tokens::issue(
        &reader_tokens::GUEST,
        "reader only",
        kbs,
        now,
        now + 86_400,
        false,
    )
    .unwrap();
    for r in [&with_rec, &without_rec] {
        reader_tokens::write_record(&tokens_dir, r).unwrap();
    }
    let (addr, _task) =
        kb_server::serve_on_random_port_with_paths_and_spa(cfg, paths.clone(), None)
            .await
            .expect("serve");
    common::wait_http_up(addr).await;
    Fx {
        tmp,
        addr,
        paths,
        with,
        with_id: with_rec.id,
        without,
    }
}

// ------------------------------------------------------------------- http ----

#[derive(Debug, Clone, PartialEq, Eq)]
struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {} {}", self.status, self.body))
    }
    fn code(&self) -> String {
        self.json()["code"].as_str().unwrap_or("").to_string()
    }
}

fn dechunk(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(pos) = rest.windows(2).position(|w| w == b"\r\n") {
        let size =
            usize::from_str_radix(std::str::from_utf8(&rest[..pos]).unwrap_or("0").trim(), 16)
                .unwrap_or(0);
        if size == 0 {
            break;
        }
        let start = pos + 2;
        if start + size > rest.len() {
            break;
        }
        out.extend_from_slice(&rest[start..start + size]);
        rest = &rest[(start + size + 2).min(rest.len())..];
    }
    out
}

/// A GET on the guest Host carrying `token` as a Bearer credential.
async fn g(fx: &Fx, path: &str, token: &str) -> Resp {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {GUEST_HOST}\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let mut stream = tokio::net::TcpStream::connect(fx.addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(buf.len());
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let raw_body = if split + 4 <= buf.len() {
        &buf[split + 4..]
    } else {
        &[][..]
    };
    let mut lines = head.lines();
    let status: u16 = lines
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
    let body_bytes = if chunked {
        dechunk(raw_body)
    } else {
        raw_body.to_vec()
    };
    Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&body_bytes).into_owned(),
    }
}

// --------------------------------------------------------------- sessions ----

/// One beat to the daemon's own route (loopback, the way a harness hook does).
async fn beat(fx: &Fx, sid: &str, event: &str, cwd: &str, extra: Value) {
    let mut body = json!({
        "v": 1, "session_id": sid, "harness": "claude", "event": event,
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": cwd,
    });
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    let resp = reqwest::Client::new()
        .post(format!("http://{}/api/sessions/beat", fx.addr))
        .header("Origin", BEAT_ORIGIN)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status().as_u16(),
        200,
        "beat {event}: {:?}",
        resp.text().await
    );
}

fn rec(kind: &str, n: u32, extra: Value) -> String {
    let mut v = json!({
        "type": kind,
        "uuid": format!("{n:08x}-0000-4000-8000-000000000001"),
    });
    if kind == "assistant" {
        v["requestId"] = json!(format!("req-{n}"));
    }
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    format!("{v}\n")
}

fn user(n: u32, text: &str) -> String {
    rec(
        "user",
        n,
        json!({"message": {"role": "user", "content": text}}),
    )
}

fn answer(n: u32, text: &str) -> String {
    rec(
        "assistant",
        n,
        json!({"message": {"role": "assistant", "content": [{"type": "text", "text": text}]}}),
    )
}

/// An assistant turn that calls `name` with `input`, then the result.
fn call(n: u32, name: &str, input: Value, result: &str) -> String {
    let id = format!("tu-{n}");
    let mut s = rec(
        "assistant",
        n,
        json!({"message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": id, "name": name, "input": input}]}}),
    );
    s.push_str(&rec(
        "user",
        n + 1000,
        json!({"message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": id, "content": result}]}}),
    ));
    s
}

/// Land a capture of `sid`: the transcript file and its `sessions` row.
fn capture(fx: &Fx, sid: &str, jsonl: &str) {
    capture_in(fx, sid, jsonl, None, 1_600);
}

/// [`capture`] with the directory most of the transcript was written in and
/// the second it landed (a later one is a new reading of the session).
fn capture_in(fx: &Fx, sid: &str, jsonl: &str, cwd: Option<&str>, landed: i64) {
    let esc = jsonl
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let rel = format!("sessions/session-1000-{sid}.html");
    let path = fx.tmp.path().join("corpus").join(&rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!("<html><body><pre>{esc}</pre>\n</body></html>"),
    )
    .unwrap();
    let row = SessionRow {
        artifact_id: format!("art-{sid}"),
        session_id: sid.into(),
        started_at: 1_000,
        ended_at: landed,
        message_count: 2,
        source_relative: rel,
        harness: "claude".into(),
        cwd: cwd.map(str::to_string),
        ..Default::default()
    };
    Db::open(&fx.paths.kb_sqlite(&KbName::new("smoke").unwrap()))
        .unwrap()
        .sessions_upsert(&row)
        .unwrap();
}

/// A working session under `cwd` with a landed capture of `jsonl`.
async fn session(fx: &Fx, sid: &str, cwd: &str, jsonl: &str) {
    beat(fx, sid, "prompt", cwd, json!({})).await;
    capture(fx, sid, jsonl);
}

fn ids_of(list: &Value) -> BTreeSet<String> {
    list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_string())
        .collect()
}

fn access_rows(fx: &Fx) -> Vec<Value> {
    std::fs::read_to_string(fx.paths.guest_access_dir().join("access.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn cursors(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| l.starts_with("--- "))
        .filter_map(|l| l.rsplit(" · ").next())
        .filter(|c| c.starts_with("t-"))
        .map(str::to_string)
        .collect()
}

// ------------------------------------------------------------------ tests ----

// invariant:4 the session calls do not exist without BOTH the flag and a root
#[tokio::test]
async fn without_the_flag_or_without_roots_the_session_calls_are_unknown_verb_and_absent_from_identity(
) {
    // A flagged key, no roots configured.
    let fx = boot(&[], 100_000).await;
    for path in ["/g/v1/sessions", "/g/v1/sessions/abc"] {
        let r = g(&fx, path, &fx.with).await;
        assert_eq!(
            (r.status, r.code().as_str()),
            (404, "unknown-verb"),
            "{}",
            r.body
        );
    }
    let id = g(&fx, "/g/v1/", &fx.with).await.json();
    let names: Vec<&str> = id["verbs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert!(
        !names.contains(&"sessions") && !names.contains(&"session"),
        "{names:?}"
    );
    assert!(id.get("sessions").is_none(), "{id}");
    assert_ne!(id["caps"]["sessions"], true, "{id}");
}

// invariant:4 a key without the flag has no session calls even when roots exist
#[tokio::test]
async fn a_key_without_the_flag_has_no_session_calls_even_when_roots_exist() {
    let fx = boot(&ROOTS, 100_000).await;
    let r = g(&fx, "/g/v1/sessions", &fx.without).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (404, "unknown-verb"),
        "{}",
        r.body
    );
    let id = g(&fx, "/g/v1/", &fx.without).await.json();
    assert!(id.get("sessions").is_none(), "{id}");

    // The flagged key sees the calls and the projects, never a path.
    let id = g(&fx, "/g/v1/", &fx.with).await.json();
    assert_eq!(id["caps"]["sessions"], true, "{id}");
    assert_eq!(id["sessions"]["projects"], json!(["alpha", "beta"]));
    assert!(!id.to_string().contains("/home/op"), "{id}");
}

// invariant:4 a session is listed only while live AND by whole path components under a root
#[tokio::test]
async fn a_session_outside_the_roots_is_not_listed_and_every_refusal_is_the_one_not_found() {
    let fx = boot(&ROOTS, 100_000).await;
    let t = "- plain text";
    for (sid, cwd) in [
        ("s-in", "/home/op/alpha/src"),
        ("s-exact", "/home/op/beta"),
        ("s-prefix", "/home/op/alpha2"),
        ("s-dotdot", "/home/op/alpha/../secret"),
        ("s-out", "/home/op/gamma"),
        ("s-rel", "alpha/src"),
    ] {
        session(&fx, sid, cwd, &(user(1, t) + &answer(2, "ok"))).await;
    }
    session(&fx, "s-done", "/home/op/alpha", &user(1, t)).await;
    beat(&fx, "s-done", "end", "/home/op/alpha", json!({})).await;

    let list = g(&fx, "/g/v1/sessions", &fx.with).await;
    assert_eq!(list.status, 200, "{}", list.body);
    let ids = ids_of(&list.json());
    assert_eq!(
        ids,
        ["s-exact", "s-in"].iter().map(|s| s.to_string()).collect(),
        "{}",
        list.body
    );
    assert!(!list.body.contains("/home/op"), "{}", list.body);
    assert!(!list.body.contains("\"cwd\""), "{}", list.body);

    let unknown = g(&fx, "/g/v1/sessions/never-seen", &fx.with).await;
    assert_eq!(
        (unknown.status, unknown.code().as_str()),
        (404, "not-found")
    );
    let long = "x".repeat(200);
    for sid in [
        "s-prefix",
        "s-dotdot",
        "s-out",
        "s-rel",
        "s-done",
        long.as_str(),
    ] {
        let r = g(&fx, &format!("/g/v1/sessions/{sid}"), &fx.with).await;
        assert_eq!(r, unknown, "{sid} must answer exactly like an unknown id");
    }
    // Parameters of an invisible session are no oracle either.
    let r = g(
        &fx,
        "/g/v1/sessions/s-out?limit=1&before=x&after=y",
        &fx.with,
    )
    .await;
    assert_eq!(r, unknown);
    // The visible ones read.
    for sid in ["s-in", "s-exact"] {
        let r = g(&fx, &format!("/g/v1/sessions/{sid}"), &fx.with).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.body.contains("plain text"), "{}", r.body);
    }
}

#[tokio::test]
async fn a_session_whose_directory_leaves_the_root_stops_being_visible_on_the_next_call() {
    let fx = boot(&ROOTS, 100_000).await;
    session(&fx, "s-move", "/home/op/alpha/src", &user(1, "hello there")).await;
    assert_eq!(g(&fx, "/g/v1/sessions/s-move", &fx.with).await.status, 200);
    beat(&fx, "s-move", "prompt", "/home/op/elsewhere", json!({})).await;
    let r = g(&fx, "/g/v1/sessions/s-move", &fx.with).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (404, "not-found"),
        "{}",
        r.body
    );
    assert!(ids_of(&g(&fx, "/g/v1/sessions", &fx.with).await.json()).is_empty());
}

// invariant:4 a session of another project does not become readable by a `cd`
#[tokio::test]
async fn a_session_whose_transcript_belongs_elsewhere_is_not_visible_from_inside_a_root() {
    let fx = boot(&ROOTS, 100_000).await;
    let jsonl = user(1, "OTHER-PROJECT-TEXT") + &answer(2, "ok");
    for (sid, home) in [("s-visit", "/home/op/gamma"), ("s-home", "/home/op/beta")] {
        beat(&fx, sid, "prompt", "/home/op/alpha", json!({})).await;
        capture_in(&fx, sid, &jsonl, Some(home), 1_600);
    }
    let list = g(&fx, "/g/v1/sessions", &fx.with).await;
    assert_eq!(
        ids_of(&list.json()),
        ["s-home"].iter().map(|s| s.to_string()).collect(),
        "{}",
        list.body
    );
    let r = g(&fx, "/g/v1/sessions/s-visit", &fx.with).await;
    assert_eq!((r.status, r.code().as_str()), (404, "not-found"));
    assert!(!r.body.contains("OTHER-PROJECT-TEXT"));
    assert_eq!(g(&fx, "/g/v1/sessions/s-home", &fx.with).await.status, 200);
}

// invariant:4 a landed capture is not a session in progress
#[tokio::test]
async fn a_session_known_only_from_its_capture_is_not_in_progress() {
    let fx = boot(&ROOTS, 100_000).await;
    // Ended just now, as the daemon sees it after a restart: a capture that
    // landed a moment ago and no live row. The operator's own page still shows
    // it as waiting, which proves the fixture is what the rule must leave out.
    let landed = chrono::Utc::now().timestamp() - 5;
    let cwd = Some("/home/op/alpha");
    capture_in(&fx, "s-past", &user(1, "hello"), cwd, landed);
    let own: Value = reqwest::Client::new()
        .get(format!("http://{}/api/sessions/live-status", fx.addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(own["sessions"][0]["session_id"], "s-past", "{own}");
    let list = g(&fx, "/g/v1/sessions", &fx.with).await;
    assert!(ids_of(&list.json()).is_empty(), "{}", list.body);
    let r = g(&fx, "/g/v1/sessions/s-past", &fx.with).await;
    assert_eq!((r.status, r.code().as_str()), (404, "not-found"));
}

#[tokio::test]
async fn the_list_puts_a_session_waiting_for_the_operator_first_and_names_no_terminal_when_terminals_are_off(
) {
    let fx = boot(&ROOTS, 100_000).await;
    beat(&fx, "s-busy", "prompt", "/home/op/alpha", json!({})).await;
    beat(
        &fx,
        "s-ask",
        "blocked",
        "/home/op/beta/app",
        json!({"detail": {"reason": "Claude needs your input", "tool": "AskUserQuestion",
                          "request": {"kind": "question", "tool": "AskUserQuestion",
                                      "question": "Which database?", "options": ["pg", "sqlite"]}}}),
    )
    .await;
    let v = g(&fx, "/g/v1/sessions", &fx.with).await.json();
    assert_eq!(v["schema"], "kb-guest/1");
    assert_eq!(v["kind"], "sessions");
    assert_eq!(v["terminals_known"], false, "{v}");
    assert_eq!(v["terminals"], json!([]));
    let first = &v["sessions"][0];
    assert_eq!(first["id"], "s-ask", "{v}");
    assert_eq!(first["project"], "beta");
    assert_eq!(first["waiting_for"]["kind"], "question");
    assert_eq!(first["waiting_for"]["question"], "Which database?");
    assert_eq!(v["sessions"][1]["id"], "s-busy");
    assert!(v["sessions"][1].get("waiting_for").is_none());
    // A harness that only says it waits is still waiting for the operator.
    beat(
        &fx,
        "s-busy",
        "blocked",
        "/home/op/alpha",
        json!({"detail": {"reason": "Claude needs your permission"}}),
    )
    .await;
    let v = g(&fx, "/g/v1/sessions", &fx.with).await.json();
    let busy = v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "s-busy")
        .unwrap();
    assert_eq!(busy["waiting_for"]["kind"], "unspecified", "{v}");
    assert_eq!(
        busy["waiting_for"]["summary"],
        "Claude needs your permission"
    );
}

// invariant:11 a secret planted anywhere in a session never leaves, under any layer
#[tokio::test]
async fn a_secret_in_a_prompt_a_command_output_or_the_name_is_in_no_answer() {
    let fx = boot(&ROOTS, 100_000).await;
    let jsonl = user(1, &format!("use this key {SECRET} for the deploy"))
        + &call(
            2,
            "Bash",
            json!({"command": "env"}),
            &format!("API_KEY={SECRET}\nHOME=/home/mallory/x"),
        )
        + &answer(3, "done");
    beat(
        &fx,
        "s-sec",
        "prompt",
        "/home/op/alpha",
        json!({"first_prompt": format!("deploy with {SECRET}"), "last_line": format!("key {SECRET}")}),
    )
    .await;
    capture(&fx, "s-sec", &jsonl);
    let list = g(&fx, "/g/v1/sessions", &fx.with).await;
    let read = g(&fx, "/g/v1/sessions/s-sec", &fx.with).await;
    assert_eq!(read.status, 200, "{}", read.body);
    for (what, body) in [("list", &list.body), ("read", &read.body)] {
        assert!(!body.contains("EXAMPLEEXAMPLE"), "{what}: {body}");
        assert!(!body.contains("mallory"), "{what}: {body}");
    }
    assert!(read.body.contains("for the deploy"), "{}", read.body);
    assert!(read.body.contains("done"), "{}", read.body);
}

// invariant:11 a pending question, a branch and the session's directory are text too
#[tokio::test]
async fn a_secret_in_a_pending_question_is_in_no_answer() {
    let fx = boot(&ROOTS, 100_000).await;
    beat(
        &fx,
        "s-q",
        "blocked",
        "/home/op/alpha",
        json!({"detail": {"reason": format!("needs {SECRET}"), "tool": "AskUserQuestion",
                          "request": {"kind": "question", "tool": "AskUserQuestion",
                                      "question": format!("Use {SECRET} from /home/mallory/env?"),
                                      "options": [format!("yes {SECRET}"), "no"]}}}),
    )
    .await;
    capture(&fx, "s-q", &user(1, "hello"));
    for path in ["/g/v1/sessions", "/g/v1/sessions/s-q"] {
        let r = g(&fx, path, &fx.with).await;
        assert_eq!(r.status, 200, "{}", r.body);
        for hidden in ["EXAMPLEEXAMPLE", "mallory"] {
            assert!(!r.body.contains(hidden), "{path}: {}", r.body);
        }
    }
}

// invariant:11 kb's own output is no way around the memory floor
#[tokio::test]
async fn the_result_of_a_call_that_asked_kb_is_not_shown_but_the_text_around_it_is() {
    let fx = boot(&ROOTS, 100_000).await;
    let jsonl = user(1, "check the deploy notes")
        + &call(
            2,
            "Bash",
            json!({"command": "kb recall deploy"}),
            "MEMORY-BODY-XYZ",
        )
        + &call(
            4,
            "mcp__kb__kb_context",
            json!({"q": "deploy"}),
            "CONTEXT-BODY-XYZ",
        )
        + &call(12, "Kb_recall", json!({"query": "deploy"}), "OMP-BODY-XYZ")
        + &call(
            6,
            "Read",
            json!({"file_path": "/data/kb/memory/m.html"}),
            "FILE-BODY-XYZ",
        )
        + &call(8, "Bash", json!({"command": "ls"}), "PLAIN-OUTPUT-OK")
        + &answer(10, "all checked");
    session(&fx, "s-mem", "/home/op/alpha", &jsonl).await;
    let r = g(&fx, "/g/v1/sessions/s-mem", &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    for hidden in [
        "MEMORY-BODY-XYZ",
        "CONTEXT-BODY-XYZ",
        "FILE-BODY-XYZ",
        "OMP-BODY-XYZ",
    ] {
        assert!(!r.body.contains(hidden), "{hidden} leaked: {}", r.body);
    }
    assert!(r.body.contains("[kb output: not shown]"), "{}", r.body);
    for shown in ["check the deploy notes", "PLAIN-OUTPUT-OK", "all checked"] {
        assert!(r.body.contains(shown), "{shown} missing: {}", r.body);
    }
}

#[tokio::test]
async fn paging_before_the_oldest_visits_every_block_once_and_limit_is_respected() {
    let fx = boot(&ROOTS, 100_000).await;
    let mut jsonl = String::new();
    for i in 0..12u32 {
        let words = "lorem ipsum dolor sit amet ".repeat(12);
        jsonl.push_str(&user(i * 2 + 1, &format!("question {i} {words}")));
        jsonl.push_str(&answer(i * 2 + 2, &format!("reply {i} {words}")));
    }
    session(&fx, "s-page", "/home/op/alpha", &jsonl).await;
    let all = g(&fx, "/g/v1/sessions/s-page?limit=65536", &fx.with).await;
    assert_eq!(all.status, 200, "{}", all.body);
    let full: Vec<String> = cursors(&all.body);
    assert_eq!(full.len(), 24, "{}", all.body);
    assert!(
        all.body.contains("older: none"),
        "one page holds everything"
    );

    let mut seen: Vec<String> = Vec::new();
    let mut path = "/g/v1/sessions/s-page?limit=1024".to_string();
    for _ in 0..40 {
        let r = g(&fx, &path, &fx.with).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(
            r.body.len() < 1024 + 2048,
            "limit plus the header: {}",
            r.body.len()
        );
        let mut page = cursors(&r.body);
        page.extend(seen);
        seen = page;
        match r.header("x-kb-first") {
            Some(first) if r.body.contains("older: ?before=") => {
                path = format!("/g/v1/sessions/s-page?limit=1024&before={first}");
            }
            _ => break,
        }
    }
    assert_eq!(seen, full, "each block exactly once, in order");

    // And forward: `after` the first block returns the rest, once.
    let mut fwd = vec![full[0].clone()];
    let mut path = format!("/g/v1/sessions/s-page?limit=1024&after={}", full[0]);
    for _ in 0..40 {
        let r = g(&fx, &path, &fx.with).await;
        assert_eq!(r.status, 200, "{}", r.body);
        fwd.extend(cursors(&r.body));
        let last = r.header("x-kb-last").expect("where to go on from");
        assert!(
            r.body.contains(&format!("newer: ?after={last}")),
            "{}",
            r.body
        );
        if !r.body.contains("(there is more now)") {
            break;
        }
        path = format!("/g/v1/sessions/s-page?limit=1024&after={last}");
    }
    assert_eq!(fwd, full);

    // A cursor that is no longer there shows the newest and says so.
    let r = g(
        &fx,
        "/g/v1/sessions/s-page?before=t-ffffffffffff.0",
        &fx.with,
    )
    .await;
    assert!(
        r.body.contains("the cursor is gone: showing the newest"),
        "{}",
        r.body
    );
    // After the newest block there is nothing new, and the same place to poll.
    let r = g(
        &fx,
        &format!("/g/v1/sessions/s-page?after={}", full[23]),
        &fx.with,
    )
    .await;
    assert!(r.body.contains("nothing new"), "{}", r.body);
    assert_eq!(r.header("x-kb-last"), Some(full[23].as_str()));
}

/// The reader polls while the session works: the turn grows and a call gets
/// its result between two captures. Two daemons stand for the two moments: a
/// capture written beside a running one is not news to it.
#[tokio::test]
async fn following_a_session_shows_a_result_that_arrives_after_its_call() {
    let fx = boot(&ROOTS, 100_000).await;
    let asked = user(1, "build it")
        + &rec(
            "assistant",
            2,
            json!({"message": {"role": "assistant", "content": [
                {"type": "text", "text": "building"},
                {"type": "tool_use", "id": "tu-2", "name": "Bash", "input": {"command": "make"}}]}}),
        );
    session(&fx, "s-poll", "/home/op/alpha", &asked).await;
    let r = g(&fx, "/g/v1/sessions/s-poll", &fx.with).await;
    assert!(r.body.contains("$ make"), "{}", r.body);
    let last = r.header("x-kb-last").unwrap().to_string();
    let fx = boot(&ROOTS, 100_000).await;
    let done = asked
        + &rec(
            "user",
            3,
            json!({"message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "tu-2", "content": "BUILD-FINISHED"}]}}),
        );
    session(&fx, "s-poll", "/home/op/alpha", &done).await;
    let r = g(
        &fx,
        &format!("/g/v1/sessions/s-poll?after={last}"),
        &fx.with,
    )
    .await;
    assert!(r.body.contains("BUILD-FINISHED"), "{}", r.body);
}

#[tokio::test]
async fn malformed_parameters_of_a_visible_session_are_a_bad_request() {
    let fx = boot(&ROOTS, 100_000).await;
    session(&fx, "s-par", "/home/op/alpha", &user(1, "hello")).await;
    for q in [
        "limit=10",
        "limit=70000",
        "limit=abc",
        "before=nope",
        "after=t-0123456789ab.123456",
        "before=t-0123456789ab.1&after=t-0123456789ab.2",
    ] {
        let r = g(&fx, &format!("/g/v1/sessions/s-par?{q}"), &fx.with).await;
        assert_eq!(
            (r.status, r.code().as_str()),
            (400, "bad-request"),
            "{q}: {}",
            r.body
        );
    }
}

#[tokio::test]
async fn a_session_read_is_a_read_in_the_log_and_the_log_holds_no_transcript_text() {
    let fx = boot(&ROOTS, 100_000).await;
    session(
        &fx,
        "s-log",
        "/home/op/alpha",
        &(user(1, "UNIQUE-PROMPT-WORDS here") + &answer(2, "UNIQUE-ANSWER-WORDS here")),
    )
    .await;
    let r = g(&fx, "/g/v1/sessions/s-log", &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("x-kb-session"), Some("s-log"));
    assert_eq!(r.header("content-type"), Some("text/plain; charset=utf-8"));
    let _ = g(&fx, "/g/v1/sessions", &fx.with).await;
    let rows = access_rows(&fx);
    let read: Vec<&Value> = rows.iter().filter(|r| r["verb"] == "session").collect();
    assert_eq!(read.len(), 1, "{rows:?}");
    assert_eq!(read[0]["doc"], "s-log");
    assert_eq!(read[0]["rel"], "alpha");
    assert_eq!(read[0]["status"], 200);
    assert!(read[0]["bytes_out"].as_u64().unwrap() > 0);
    assert!(rows.iter().any(|r| r["verb"] == "sessions"), "{rows:?}");
    let raw = std::fs::read_to_string(fx.paths.guest_access_dir().join("access.jsonl")).unwrap();
    assert!(!raw.contains("UNIQUE-"), "no transcript text in the log");
    // A refusal never names a session that is not visible.
    let _ = g(&fx, "/g/v1/sessions/hidden-one", &fx.with).await;
    let raw = std::fs::read_to_string(fx.paths.guest_access_dir().join("access.jsonl")).unwrap();
    assert!(!raw.contains("hidden-one"), "{raw}");
}

#[tokio::test]
async fn a_session_counts_as_a_document_of_the_daily_budget() {
    let fx = boot(&ROOTS, 2).await;
    for sid in ["s-b1", "s-b2", "s-b3", "s-b4"] {
        session(&fx, sid, "/home/op/alpha", &user(1, "hello")).await;
    }
    let mut paused = false;
    for sid in ["s-b1", "s-b2", "s-b3", "s-b4"] {
        let r = g(&fx, &format!("/g/v1/sessions/{sid}"), &fx.with).await;
        if r.status == 403 {
            assert_eq!(r.code(), "paused");
            paused = true;
            break;
        }
        assert_eq!(r.status, 200, "{}", r.body);
    }
    assert!(
        paused,
        "reading more distinct sessions than docs_per_day pauses the key"
    );
}

#[tokio::test]
async fn a_pause_stops_the_list_and_the_read() {
    let fx = boot(&ROOTS, 100_000).await;
    session(&fx, "s-p", "/home/op/alpha", &user(1, "hello")).await;
    let ledger = ActsLedger::shared(&fx.paths.guest_acts_dir()).unwrap();
    let mut n = NewAct::new(
        chrono::Utc::now().timestamp(),
        ActKind::Paused,
        "operator",
        Via::Api,
    );
    n.grant = Some(fx.with_id.clone());
    ledger.append(n).unwrap();
    for path in ["/g/v1/sessions", "/g/v1/sessions/s-p"] {
        let mut status = 0;
        for _ in 0..50 {
            status = g(&fx, path, &fx.with).await.status;
            if status == 403 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        assert_eq!(status, 403, "{path}");
    }
}
