//! `GET /api/terms/{id}/ls?recent=1` (FILERECENT) over the REAL router with
//! a FAKE scripted unix runner that speaks `fs_recent`.
//!
//! The fake records every request, so "dials `fs_recent` exactly once with
//! the id" and "the runner was never dialled" are observable assertions.
//! The gate matrix itself (every refusal row, runner never dialled) lives
//! in `terms_gate.rs`, which lists `ls?recent=1`. Every payload is
//! synthetic.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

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

struct Stack {
    _tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
}

async fn boot(socket: &std::path::Path) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
    let terminal = TerminalSection {
        enabled: Some(true),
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
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    Stack { _tmp: tmp, addr }
}

struct Fake {
    reqs: Arc<Mutex<Vec<serde_json::Value>>>,
    /// The raw reply line (without the newline) for `fs_recent`.
    reply: Arc<Mutex<String>>,
    socket: std::path::PathBuf,
}

impl Fake {
    fn requests(&self, op: &str) -> Vec<serde_json::Value> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["op"] == op)
            .cloned()
            .collect()
    }

    fn set_reply(&self, line: &str) {
        *self.reply.lock().unwrap() = line.to_string();
    }
}

const GOOD: &str = r#"{"status":"ok","data":{"since_unix":1700000000,"entries":[{"path":"a/b/out.txt","name":"out.txt","bytes":12,"mtime_unix":1700000200},{"path":"notes.md","name":"notes.md","bytes":3,"mtime_unix":1700000100}],"truncated":false,"skipped":1}}"#;

fn spawn_fake(dir: &std::path::Path) -> Fake {
    let sock = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let reqs: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let reply = Arc::new(Mutex::new(GOOD.to_string()));
    let (r, p) = (reqs.clone(), reply.clone());
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => return,
            };
            let (r, p) = (r.clone(), p.clone());
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let parsed: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                r.lock().unwrap().push(parsed);
                let head = format!("{}\n", p.lock().unwrap());
                let mut stream = reader.into_inner();
                let _ = stream.write_all(head.as_bytes()).await;
            });
        }
    });
    Fake {
        reqs,
        reply,
        socket: sock,
    }
}

fn err_line(code: &str, message: &str) -> String {
    format!("{{\"status\":\"err\",\"code\":\"{code}\",\"message\":\"{message}\"}}")
}

/// A browser-shaped same-origin fetch: the intent header, no Origin.
fn get(addr: std::net::SocketAddr, route: &str, query: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .get(format!("http://{addr}/api/terms/{TERM_ID}/{route}{query}"))
        .header("x-kb-intent", "terminal")
}

async fn problem_type(resp: reqwest::Response) -> (u16, String) {
    let status = resp.status().as_u16();
    let v: serde_json::Value = resp.json().await.unwrap_or_default();
    (status, v["type"].as_str().unwrap_or_default().to_string())
}

fn hdr(resp: &reqwest::Response, name: &str) -> String {
    resp.headers()
        .get(name)
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default()
}

#[tokio::test]
async fn recent_dials_fs_recent_exactly_once_and_relays_the_answer_no_store() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake.socket).await;
    let resp = get(st.addr, "ls", "?recent=1").send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(hdr(&resp, "cache-control"), "no-store");
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["since_unix"], 1_700_000_000);
    assert_eq!(v["truncated"], false);
    assert_eq!(v["skipped"], 1);
    let paths: Vec<&str> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec!["a/b/out.txt", "notes.md"], "server order kept");
    assert_eq!(v["entries"][0]["name"], "out.txt");
    assert_eq!(v["entries"][0]["bytes"], 12);
    let calls = fake.requests("fs_recent");
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0]["id"], TERM_ID);
    assert!(fake.requests("fs_ls").is_empty());
}

#[tokio::test]
async fn a_recent_request_with_a_path_a_root_or_a_loose_flag_is_400_and_never_dials() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake.socket).await;
    for q in [
        "?recent=1&path=x",
        "?recent=1&root=up",
        "?recent=1&root=browse:0",
        "?recent=true",
        "?recent=0",
        "?recent=",
        "?recent=11",
    ] {
        let resp = get(st.addr, "ls", q).send().await.unwrap();
        let (status, urn) = problem_type(resp).await;
        assert_eq!(
            (status, urn.as_str()),
            (400, "urn:kb:errors:bad-request"),
            "{q}"
        );
    }
    assert!(fake.requests("fs_recent").is_empty());
    assert!(fake.requests("fs_ls").is_empty());
}

#[tokio::test]
async fn an_explicit_cwd_root_is_accepted() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake.socket).await;
    let resp = get(st.addr, "ls", "?recent=1&root=cwd")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(fake.requests("fs_recent").len(), 1);
}

#[tokio::test]
async fn an_old_runner_unknown_variant_is_501_runner_too_old_other_bad_requests_stay_400() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake.socket).await;
    fake.set_reply(&err_line(
        "bad-request",
        "bad request: unknown variant `fs_recent`, expected one of `list`, `launch`",
    ));
    let resp = get(st.addr, "ls", "?recent=1").send().await.unwrap();
    assert_eq!(hdr(&resp, "cache-control"), "no-store");
    let (status, urn) = problem_type(resp).await;
    assert_eq!(
        (status, urn.as_str()),
        (501, "urn:kb:errors:terminal-runner-too-old")
    );

    fake.set_reply(&err_line("bad-request", "some other complaint"));
    let resp = get(st.addr, "ls", "?recent=1").send().await.unwrap();
    let (status, urn) = problem_type(resp).await;
    assert_eq!((status, urn.as_str()), (400, "urn:kb:errors:bad-request"));

    fake.set_reply(&err_line(
        "bad-request",
        "bad request: unknown variant `fs_other`, expected one of `list`",
    ));
    let resp = get(st.addr, "ls", "?recent=1").send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 400);
}

#[tokio::test]
async fn a_runner_refusal_maps_and_an_unreadable_answer_is_502() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake.socket).await;
    fake.set_reply(&err_line("not-found", "no start time recorded"));
    let resp = get(st.addr, "ls", "?recent=1").send().await.unwrap();
    let (status, urn) = problem_type(resp).await;
    assert_eq!(
        (status, urn.as_str()),
        (404, "urn:kb:errors:terminal-not-found")
    );

    fake.set_reply(r#"{"status":"ok","data":{"entries":"nope"}}"#);
    let resp = get(st.addr, "ls", "?recent=1").send().await.unwrap();
    let (status, urn) = problem_type(resp).await;
    assert_eq!(
        (status, urn.as_str()),
        (502, "urn:kb:errors:terminal-bad-reply")
    );
}

#[tokio::test]
async fn a_dead_runner_is_a_503_for_recent() {
    let tmp = tempfile::tempdir().unwrap();
    let st = boot(&tmp.path().join("no-such-runner.sock")).await;
    let resp = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        get(st.addr, "ls", "?recent=1").send(),
    )
    .await
    .expect("must answer, not hang")
    .unwrap();
    let (status, urn) = problem_type(resp).await;
    assert_eq!(
        (status, urn.as_str()),
        (503, "urn:kb:errors:terminal-runner-unavailable")
    );
}

#[tokio::test]
async fn a_recent_request_without_the_intent_header_never_reaches_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake.socket).await;
    let resp = reqwest::Client::new()
        .get(format!(
            "http://{}/api/terms/{TERM_ID}/ls?recent=1",
            st.addr
        ))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_client_error());
    assert!(fake.requests("fs_recent").is_empty());
}
