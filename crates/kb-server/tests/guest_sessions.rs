//! GSESS - a guest key may follow the sessions in progress, through the REAL
//! router. `GET /g/v1/sessions` and `GET /g/v1/sessions/{id}`.
//!
//! The sessions are made the way the daemon learns them: a beat to
//! `/api/sessions/beat` (the live row, which carries the working directory) and
//! a landed capture (a transcript file plus a `sessions` row). Projects are
//! `alpha` and `beta`; every path is invented. Each test names the property it
//! pins.

mod common;

use common::fake_runner::{spawn_fake_with, term_entry, Fake};

use kb_core::config::{
    DaemonSection, DefaultsSection, GuestSection, KbConfig, KbSection, ServerSection,
    TerminalSection, UiSection,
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
    boot_with(roots, docs_per_day, TerminalSection::default()).await
}

async fn boot_with(roots: &[&str], docs_per_day: u32, terminal: TerminalSection) -> Fx {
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
        terminal,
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

// invariant:4 the groups of the operator are no part of what a guest reads
#[tokio::test]
async fn no_group_name_reaches_the_guest_host() {
    let fx = boot(&ROOTS, 100_000).await;
    // Written before anything read the file.
    let groups = json!({
        "schema": "kb-groups/1",
        "rev": 1,
        "groups": [{"id": "g_0123456789ab", "name": "Quagmire canary", "created_unix": 1}],
        "sessions": {"s-in": {"group": "g_0123456789ab", "by": "you", "at_unix": 2}},
    });
    std::fs::create_dir_all(&fx.paths.state).unwrap();
    std::fs::write(fx.paths.groups_file(), groups.to_string()).unwrap();
    let body = user(1, "- plain text") + &answer(2, "ok");
    session(&fx, "s-in", "/home/op/alpha/src", &body).await;

    // The daemon does know the group.
    let url = format!("http://{}/api/groups?session=s-in", fx.addr);
    let own = reqwest::Client::new()
        .get(url)
        .header("Authorization", "Bearer operator-bearer-fixture-0123456789")
        .send()
        .await
        .unwrap();
    let own: Value = own.json().await.unwrap();
    assert_eq!(own["of_session"]["name"], "Quagmire canary", "{own}");

    for path in [
        "/g/v1/sessions",
        "/g/v1/sessions/s-in",
        "/g/v1/sessions?group=g_0123456789ab",
        "/api/groups?session=s-in",
        "/api/sessions?group=g_0123456789ab",
    ] {
        let r = g(&fx, path, &fx.with).await;
        assert!(!r.body.contains("Quagmire"), "{path}: {}", r.body);
    }
}

// invariant:4 the name a person gave a session is for that person's own pages
#[tokio::test]
async fn no_given_name_reaches_the_guest_host() {
    let fx = boot(&ROOTS, 100_000).await;
    let body = user(1, "- plain text") + &answer(2, "ok");
    session(&fx, "s-in", "/home/op/alpha/src", &body).await;
    let before = g(&fx, "/g/v1/sessions", &fx.with).await;
    let name = |r: &Resp| {
        let list: Value = serde_json::from_str(&r.body).unwrap();
        list["sessions"][0]["name"].clone()
    };

    let named = reqwest::Client::new()
        .put(format!("http://{}/api/sessions/s-in/name", fx.addr))
        .header("Origin", BEAT_ORIGIN)
        .json(&json!({"name": "Quagmire canary"}))
        .send()
        .await
        .unwrap();
    assert_eq!(named.status().as_u16(), 200);
    let own = reqwest::get(format!("http://{}/api/sessions/live-status", fx.addr));
    let own: Value = own.await.unwrap().json().await.unwrap();
    assert_eq!(own["sessions"][0]["name"], "Quagmire canary", "{own}");

    let after = g(&fx, "/g/v1/sessions", &fx.with).await;
    assert_eq!(name(&after), name(&before));
    let read = g(&fx, "/g/v1/sessions/s-in", &fx.with).await;
    assert_eq!(read.status, 200, "{}", read.body);
    for r in [&after, &read] {
        assert!(!r.body.contains("Quagmire"), "{}", r.body);
    }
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

// ----------------------------------------------------- the live terminal ----
//
// GTAIL. A session's text is the landed capture joined with what the live
// terminal holds beyond it. The terminal side is the fake runner the terminal
// tail tests use: it serves `fs_tail` by running the runner's real reader on a
// synthetic transcript, so the daemon's binding, scrub, interpretation and
// cache run for real. Sessions are bound the way a harness hook binds them: a
// `start` beat whose pid is the pane's pid.

/// The cwd of the sessions below: under the `alpha` root.
const WORK: &str = "/home/op/alpha/app";

/// A daemon with the terminal tier on, pointed at `fake`, whose runner
/// directory is primed (the daemon only verifies a claim against a directory
/// it has read).
async fn term_fx(fake: &Fake) -> Fx {
    let fx = boot_with(
        &ROOTS,
        100_000,
        TerminalSection {
            enabled: Some(true),
            runner_socket: Some(fake.socket.clone()),
            ..Default::default()
        },
    )
    .await;
    let list = reqwest::Client::new()
        .get(format!("http://{}/api/terms", fx.addr))
        .header("Origin", format!("http://{}", fx.addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(list.status().as_u16(), 200);
    fx
}

/// `sid` runs in `cwd` inside terminal `term` (whose pane pid is `pid`).
async fn in_terminal(fx: &Fx, sid: &str, cwd: &str, term: &str, pid: i64, harness: &str) {
    beat(
        fx,
        sid,
        "start",
        cwd,
        json!({"pid": pid, "term": term, "harness": harness}),
    )
    .await;
}

/// One terminal of the default shape: `term0001`, pane pid 5001, a claude
/// session `sid` bound to it, `work` as its directory.
async fn one_terminal(sid: &str) -> (Fake, Fx) {
    let fake = spawn_fake_with(vec![term_entry("term0001", WORK, 5001, "claude")]);
    let fx = term_fx(&fake).await;
    in_terminal(&fx, sid, WORK, "term0001", 5001, "claude").await;
    (fake, fx)
}

/// An assistant record that continues the message of record `of` (the turn
/// grows; same request id).
fn more(n: u32, of: u32, text: &str) -> String {
    rec(
        "assistant",
        n,
        json!({"requestId": format!("req-{of}"),
               "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}}),
    )
}

/// What the memory hook injects before a prompt.
fn injection(n: u32, text: &str) -> String {
    rec(
        "attachment",
        n,
        json!({"attachment": {"type": "hook_additional_context",
            "content": [format!("Relevant memories from kb (recall - these persist across sessions):\n- {text}  [notes]  (id 4c1d9a77bb21)")],
            "hookName": "UserPromptSubmit", "hookEvent": "UserPromptSubmit"}}),
    )
}

fn once(body: &str, what: &str) {
    assert_eq!(body.matches(what).count(), 1, "{what} once: {body}");
}

fn in_order(body: &str, parts: &[&str]) {
    let mut at = 0;
    for p in parts {
        let i = body[at..]
            .find(p)
            .unwrap_or_else(|| panic!("{p} missing or out of order: {body}"));
        at += i + p.len();
    }
}

const GAP: &str = "[some turns between the capture and the live terminal are not available]";

// invariant:11 with nothing captured the answer comes from the terminal alone
#[tokio::test]
async fn with_nothing_captured_the_answer_is_the_live_terminal_and_says_so() {
    let (fake, fx) = one_terminal("s-live").await;
    fake.write_of(
        WORK,
        "s-live",
        &(user(1, "TERMINAL-PROMPT here") + &answer(2, "TERMINAL-ANSWER here")),
    );
    let r = g(&fx, "/g/v1/sessions/s-live", &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    in_order(&r.body, &["TERMINAL-PROMPT", "TERMINAL-ANSWER"]);
    assert!(
        r.body
            .contains("source: the live terminal (nothing captured yet)."),
        "{}",
        r.body
    );
    assert!(r.body.contains("in a terminal"), "{}", r.body);
    assert!(!fake.tail_requests().is_empty());
}

// invariant:11 capture and terminal are one transcript: each turn once, in order
#[tokio::test]
async fn a_capture_and_newer_turns_in_the_terminal_read_as_one_transcript_each_turn_once() {
    let (fake, fx) = one_terminal("s-join").await;
    let captured = user(1, "FIRST-PROMPT") + &answer(2, "FIRST-ANSWER");
    capture(&fx, "s-join", &captured);
    // The terminal holds everything the capture does and what came after,
    // the last turn still being written.
    fake.write_of(
        WORK,
        "s-join",
        &(captured + &user(3, "SECOND-PROMPT") + &answer(4, "ANSWER-UNDER-WAY")),
    );
    let r = g(&fx, "/g/v1/sessions/s-join", &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    for t in [
        "FIRST-PROMPT",
        "FIRST-ANSWER",
        "SECOND-PROMPT",
        "ANSWER-UNDER-WAY",
    ] {
        once(&r.body, t);
    }
    in_order(
        &r.body,
        &[
            "FIRST-PROMPT",
            "FIRST-ANSWER",
            "SECOND-PROMPT",
            "ANSWER-UNDER-WAY",
        ],
    );
    assert!(
        r.body.contains("plus the live terminal."),
        "source names both: {}",
        r.body
    );
    assert!(r.body.contains("captured "), "{}", r.body);
    assert!(!r.body.contains(GAP), "{}", r.body);
}

// invariant:11 a turn that grew since the capture is the terminal's, not both
#[tokio::test]
async fn a_captured_turn_that_has_grown_in_the_terminal_is_replaced_not_repeated() {
    let (fake, fx) = one_terminal("s-grow").await;
    let captured = user(1, "GROW-PROMPT") + &answer(2, "BLOCK-ONE");
    capture(&fx, "s-grow", &captured);
    fake.write_of(WORK, "s-grow", &(captured + &more(3, 2, "BLOCK-TWO")));
    let r = g(&fx, "/g/v1/sessions/s-grow", &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    for t in ["GROW-PROMPT", "BLOCK-ONE", "BLOCK-TWO"] {
        once(&r.body, t);
    }
    in_order(&r.body, &["GROW-PROMPT", "BLOCK-ONE", "BLOCK-TWO"]);
}

// invariant:11 turns the terminal no longer holds are a stated gap, never papered over
#[tokio::test]
async fn when_the_terminal_window_starts_after_the_capture_ends_the_gap_is_printed() {
    let (fake, fx) = one_terminal("s-gap").await;
    capture(
        &fx,
        "s-gap",
        &(user(1, "BEFORE-GAP-PROMPT") + &answer(2, "BEFORE-GAP-ANSWER")),
    );
    // The terminal's transcript never contained the captured turns.
    fake.write_of(
        WORK,
        "s-gap",
        &(user(5, "AFTER-GAP-PROMPT") + &answer(6, "AFTER-GAP-ANSWER")),
    );
    let r = g(&fx, "/g/v1/sessions/s-gap", &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    once(&r.body, GAP);
    in_order(
        &r.body,
        &[
            "BEFORE-GAP-PROMPT",
            "BEFORE-GAP-ANSWER",
            GAP,
            "AFTER-GAP-PROMPT",
            "AFTER-GAP-ANSWER",
        ],
    );
}

// invariant:4 a runner that does not answer costs the live part, never the call
#[tokio::test]
async fn when_the_runner_does_not_answer_the_capture_is_served_and_the_text_says_what_is_missing() {
    let (fake, fx) = one_terminal("s-dead").await;
    capture(
        &fx,
        "s-dead",
        &(user(1, "CAPTURED-PROMPT") + &answer(2, "CAPTURED-ANSWER")),
    );
    fake.write_of(WORK, "s-dead", &user(9, "TERMINAL-ONLY-WORDS"));
    std::fs::remove_file(&fake.socket).unwrap();
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        g(&fx, "/g/v1/sessions/s-dead", &fx.with),
    )
    .await
    .expect("must answer, not hang");
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("CAPTURED-ANSWER"), "{}", r.body);
    assert!(!r.body.contains("TERMINAL-ONLY-WORDS"), "{}", r.body);
    assert!(
        r.body.contains("the live terminal cannot be read now"),
        "{}",
        r.body
    );
}

/// The reader polls with the last cursor while a call runs, then again.
#[tokio::test]
async fn a_poll_with_the_last_cursor_shows_the_result_of_a_call_that_was_still_running() {
    let (fake, fx) = one_terminal("s-run").await;
    let asked = user(1, "build it")
        + &rec(
            "assistant",
            2,
            json!({"message": {"role": "assistant", "content": [
                {"type": "text", "text": "building"},
                {"type": "tool_use", "id": "tu-2", "name": "Bash", "input": {"command": "make"}}]}}),
        );
    fake.write_of(WORK, "s-run", &asked);
    let r = g(&fx, "/g/v1/sessions/s-run", &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("$ make"), "{}", r.body);
    assert!(!r.body.contains("BUILD-FINISHED"), "{}", r.body);
    let last = r
        .header("x-kb-last")
        .expect("a cursor to poll from")
        .to_string();

    // The call returns; the terminal's next read is past its one-second floor.
    tokio::time::sleep(std::time::Duration::from_millis(1_200)).await;
    fake.append_of(
        WORK,
        "s-run",
        &rec(
            "user",
            3,
            json!({"message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "tu-2", "content": "BUILD-FINISHED"}]}}),
        ),
    );
    let r = g(&fx, &format!("/g/v1/sessions/s-run?after={last}"), &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("BUILD-FINISHED"), "{}", r.body);
    once(&r.body, "$ make");
}

// invariant:11 what only the terminal holds is scrubbed with every layer and
// the memory floor holds there too
#[tokio::test]
async fn a_secret_a_home_path_a_memory_injection_and_a_kb_result_only_in_the_terminal_are_in_no_answer(
) {
    let (fake, fx) = one_terminal("s-floor").await;
    capture(
        &fx,
        "s-floor",
        &(user(1, "CAPTURED-PROMPT") + &answer(2, "CAPTURED-ANSWER")),
    );
    let live = user(1, "CAPTURED-PROMPT")
        + &answer(2, "CAPTURED-ANSWER")
        + &user(3, &format!("please use {SECRET} for the push"))
        + &injection(5, "MEMORY-INJECT-XYZ")
        + &call(
            6,
            "Bash",
            json!({"command": "kb recall deploy"}),
            "KBRECALL-RESULT-XYZ",
        )
        + &call(
            8,
            "Bash",
            json!({"command": "env"}),
            &format!("API_KEY={SECRET}\nHOME=/home/mallory/x\nVISIBLE-ENV-LINE"),
        )
        + &answer(10, "LIVE-ANSWER-DONE");
    fake.write_of(WORK, "s-floor", &live);
    let r = g(&fx, "/g/v1/sessions/s-floor", &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // The terminal part is there ...
    for shown in ["please use", "VISIBLE-ENV-LINE", "LIVE-ANSWER-DONE"] {
        assert!(r.body.contains(shown), "{shown} missing: {}", r.body);
    }
    // ... and none of what must not leave.
    for hidden in [
        "EXAMPLEEXAMPLE",
        "mallory",
        "MEMORY-INJECT-XYZ",
        "KBRECALL-RESULT-XYZ",
    ] {
        assert!(!r.body.contains(hidden), "{hidden} leaked: {}", r.body);
    }
    assert!(r.body.contains("[kb call: not shown]"), "{}", r.body);
    assert!(
        r.body
            .contains("[notes from kb's memory were given to the agent here: not shown]"),
        "{}",
        r.body
    );
}

// invariant:4 a terminal bound to a session outside the roots is never read
#[tokio::test]
async fn a_bound_terminal_whose_session_is_outside_the_roots_is_the_one_not_found_and_never_read() {
    let fake = spawn_fake_with(vec![term_entry("term0001", WORK, 5001, "claude")]);
    let fx = term_fx(&fake).await;
    let elsewhere = "/home/op/gamma";
    in_terminal(&fx, "s-out", elsewhere, "term0001", 5001, "claude").await;
    fake.write_of(elsewhere, "s-out", &user(1, "OUTSIDE-TEXT"));
    fake.write_of(WORK, "s-out", &user(1, "OUTSIDE-TEXT"));
    let unknown = g(&fx, "/g/v1/sessions/never-seen", &fx.with).await;
    assert_eq!(
        (unknown.status, unknown.code().as_str()),
        (404, "not-found")
    );
    let r = g(&fx, "/g/v1/sessions/s-out", &fx.with).await;
    assert_eq!(r, unknown, "must answer exactly like an unknown id");
    assert!(!r.body.contains("OUTSIDE-TEXT"));
    assert!(
        fake.tail_requests().is_empty(),
        "the runner was asked for a transcript: {:?}",
        fake.tail_requests()
    );
}

// invariant:4 the terminals of the list are those under a root that no session holds
#[tokio::test]
async fn the_list_names_a_terminal_without_a_session_only_under_a_root_and_never_one_a_hidden_session_holds(
) {
    let fake = spawn_fake_with(vec![
        // held by a session the key sees
        term_entry("term0001", "/home/op/alpha/a", 5001, "claude"),
        // under a root, no session
        term_entry("term0002", "/home/op/beta/b", 5002, "claude"),
        // outside the roots, no session
        term_entry("term0003", "/home/op/gamma", 5003, "claude"),
        // under a root, held by a session that is outside them
        term_entry("term0004", "/home/op/alpha/c", 5004, "claude"),
    ]);
    let fx = term_fx(&fake).await;
    in_terminal(
        &fx,
        "s-seen",
        "/home/op/alpha/a",
        "term0001",
        5001,
        "claude",
    )
    .await;
    in_terminal(
        &fx,
        "s-hidden",
        "/home/op/gamma",
        "term0004",
        5004,
        "claude",
    )
    .await;
    let r = g(&fx, "/g/v1/sessions", &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["terminals_known"], true, "{v}");
    assert_eq!(
        ids_of(&v),
        ["s-seen"].iter().map(|s| s.to_string()).collect(),
        "{v}"
    );
    let terms = v["terminals"].as_array().unwrap();
    assert_eq!(terms.len(), 1, "{v}");
    assert_eq!(terms[0]["project"], "beta", "{v}");
    assert!(
        terms[0].get("id").is_none() && terms[0].get("session").is_none(),
        "{v}"
    );
    for hidden in ["term000", "s-hidden", "/home/op", "gamma"] {
        assert!(!r.body.contains(hidden), "{hidden}: {}", r.body);
    }
}

// invariant:4 the main folder of a copy is for the operator's own pages
#[tokio::test]
async fn a_key_does_not_learn_which_repository_a_copy_belongs_to() {
    let place = json!({
        "main": "/home/op/gamma/quagmire", "root": "/home/op/alpha/a", "copy": "a",
        "branch": "canary-branch"
    });
    let mut held = term_entry("term0001", "/home/op/alpha/a", 5001, "claude");
    held["place"] = place.clone();
    let mut free = term_entry("term0002", "/home/op/alpha/b", 5002, "claude");
    free["place"] = place;
    let fake = spawn_fake_with(vec![held, free]);
    let fx = term_fx(&fake).await;
    let at = "/home/op/alpha/a";
    in_terminal(&fx, "s-seen", at, "term0001", 5001, "claude").await;
    let own = reqwest::get(format!("http://{}/api/sessions/live-status", fx.addr));
    let own: Value = own.await.unwrap().json().await.unwrap();
    assert_eq!(own["sessions"][0]["project"], "quagmire", "{own}");

    let r = g(&fx, "/g/v1/sessions", &fx.with).await;
    let v = r.json();
    assert_eq!(v["sessions"][0]["project"], "alpha", "{v}");
    assert_eq!(v["terminals"][0]["project"], "alpha", "{v}");
    for hidden in ["quagmire", "gamma", "canary-branch", "/home/op"] {
        assert!(!r.body.contains(hidden), "{hidden}: {}", r.body);
    }
}

// invariant:11 a harness the tail does not read is served from its capture
#[tokio::test]
async fn a_session_of_a_harness_the_tail_does_not_support_reads_its_capture_only() {
    let fake = spawn_fake_with(vec![term_entry("term0001", WORK, 5001, "codex")]);
    let fx = term_fx(&fake).await;
    in_terminal(&fx, "s-codex", WORK, "term0001", 5001, "codex").await;
    capture(
        &fx,
        "s-codex",
        &(user(1, "CAPTURED-CODEX-PROMPT") + &answer(2, "CAPTURED-CODEX-ANSWER")),
    );
    fake.write_of(WORK, "s-codex", &user(7, "TERMINAL-CODEX-TEXT"));
    let r = g(&fx, "/g/v1/sessions/s-codex", &fx.with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("CAPTURED-CODEX-ANSWER"), "{}", r.body);
    assert!(!r.body.contains("TERMINAL-CODEX-TEXT"), "{}", r.body);
    assert!(
        r.body.contains("the live terminal cannot be read now"),
        "{}",
        r.body
    );
    assert!(
        fake.tail_requests().is_empty(),
        "{:?}",
        fake.tail_requests()
    );
}
