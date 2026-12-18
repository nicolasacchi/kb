//! BROWSEROOT over the REAL router with a FAKE scripted unix runner: the
//! `root=browse:<n>` selector of `GET /api/terms/{id}/ls` and `/file`, the
//! root labels on the listing, and the version-skew refusal. The gate rows
//! for these routes live in `terms_gate.rs`; here the point is that the
//! relay judges the index against the live config before dialling the
//! runner, sends the list only with a browse request, and never shows the
//! browser an absolute path of an extra root.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalFilesSection, TerminalSection,
    UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const TERM_ID: &str = "abcd1234";
const ROOT_A: &str = "/srv/shared/reports";
const ROOT_B: &str = "/srv/other/Data Files";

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

/// One scripted file.
#[derive(Clone, Default)]
struct FileSpec {
    data: Arc<Vec<u8>>,
    /// The `name` the runner puts in the header.
    name: String,
    mtime: i64,
    /// An `fs_get` at an offset >= this fails with `io`.
    fail_from_offset: Option<u64>,
    /// An `fs_get` at an offset >= this answers a different mtime.
    mtime_changes_from_offset: Option<u64>,
    /// Report this size in the header instead of the data length.
    size_override: Option<u64>,
}

#[derive(Default)]
struct Script {
    files: HashMap<String, FileSpec>,
    /// path -> runner error code, for either op.
    errs: HashMap<String, String>,
    /// The `fs_ls` data to answer.
    ls: Option<serde_json::Value>,
}

struct Fake {
    conns: Arc<AtomicUsize>,
    reqs: Arc<Mutex<Vec<serde_json::Value>>>,
    script: Arc<Mutex<Script>>,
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

    fn add_file(&self, path: &str, data: Vec<u8>) {
        self.script.lock().unwrap().files.insert(
            path.to_string(),
            FileSpec {
                name: path.rsplit('/').next().unwrap_or(path).to_string(),
                data: Arc::new(data),
                mtime: 1_700_000_000,
                ..Default::default()
            },
        );
    }
}

/// `code` alone answers `scripted <code>`; `code|message` carries a message.
fn err_line(spec: &str) -> String {
    let (code, message) = match spec.split_once('|') {
        Some((c, m)) => (c.to_string(), m.to_string()),
        None => (spec.to_string(), format!("scripted {spec}")),
    };
    format!("{{\"status\":\"err\",\"code\":\"{code}\",\"message\":\"{message}\"}}\n")
}

fn spawn_fake(dir: &std::path::Path) -> Fake {
    let sock = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let reqs: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let script = Arc::new(Mutex::new(Script::default()));
    let (c, r, s) = (conns.clone(), reqs.clone(), script.clone());
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => return,
            };
            c.fetch_add(1, Ordering::SeqCst);
            let (r, s) = (r.clone(), s.clone());
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let parsed: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                r.lock().unwrap().push(parsed.clone());
                let path = parsed["path"].as_str().unwrap_or_default().to_string();
                let op = parsed["op"].as_str().unwrap_or_default().to_string();
                // (header line, body bytes)
                let (head, body): (String, Vec<u8>) = {
                    let sc = s.lock().unwrap();
                    if let Some(code) = sc.errs.get(&path) {
                        (err_line(code), Vec::new())
                    } else if op == "fs_ls" {
                        match &sc.ls {
                            Some(d) => {
                                (format!("{{\"status\":\"ok\",\"data\":{d}}}\n"), Vec::new())
                            }
                            None => (err_line("not-found"), Vec::new()),
                        }
                    } else if let Some(f) = sc.files.get(&path) {
                        let offset = parsed["offset"].as_u64().unwrap_or(0);
                        let len = parsed["len"].as_u64().unwrap_or(0);
                        if f.fail_from_offset.is_some_and(|o| offset >= o) {
                            (err_line("io"), Vec::new())
                        } else {
                            let total = f.data.len() as u64;
                            let want = len.min(total.saturating_sub(offset)) as usize;
                            let start = (offset as usize).min(f.data.len());
                            let mtime = if f.mtime_changes_from_offset.is_some_and(|o| offset >= o)
                            {
                                f.mtime + 1
                            } else {
                                f.mtime
                            };
                            let name = serde_json::to_string(&f.name).unwrap();
                            (
                                format!(
                                    "{{\"status\":\"ok\",\"data\":{{\"size\":{},\"len\":{},\"mtime_unix\":{},\"name\":{}}}}}\n",
                                    f.size_override.unwrap_or(total),
                                    if f.size_override.is_some() { 0 } else { want },
                                    mtime,
                                    name
                                ),
                                if f.size_override.is_some() {
                                    Vec::new()
                                } else {
                                    f.data[start..start + want].to_vec()
                                },
                            )
                        }
                    } else {
                        (err_line("not-found"), Vec::new())
                    }
                };
                let mut stream = reader.into_inner();
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });
    Fake {
        conns,
        reqs,
        script,
        socket: sock,
    }
}

struct Stack {
    _tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
}

async fn boot(socket: &std::path::Path, roots: &[&str]) -> Stack {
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
        files: (!roots.is_empty()).then(|| TerminalFilesSection {
            browse_roots: roots.iter().map(std::path::PathBuf::from).collect(),
            ..Default::default()
        }),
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

fn listing() -> serde_json::Value {
    serde_json::json!({
        "root": "browse:0", "dir": "",
        "entries": [
            {"name":"notes.txt","kind":"file","bytes":5,"mtime_unix":1700000000,"hidden":false}
        ],
        "truncated": false, "skipped": 0
    })
}

#[tokio::test]
async fn an_unconfigured_index_is_404_unknown_root_and_the_runner_is_never_dialled() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("a", b"hello".to_vec());
    fake.script.lock().unwrap().ls = Some(listing());
    // No roots configured at all, and an index past a one-entry list.
    let cases: [&[&str]; 2] = [&[], &[ROOT_A]];
    for roots in cases {
        let st = boot(&fake.socket, roots).await;
        let bad = if roots.is_empty() {
            "browse:0"
        } else {
            "browse:1"
        };
        for route in ["ls", "file"] {
            let resp = get(st.addr, route, &format!("?root={bad}&path=a"))
                .send()
                .await
                .unwrap();
            let (status, urn) = problem_type(resp).await;
            assert_eq!(
                (status, urn.as_str()),
                (404, "urn:kb:errors:terminal-unknown-root"),
                "{route} {bad} roots={roots:?}"
            );
        }
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_root_grammar_is_validated_before_the_runner_is_dialled() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake.socket, &[ROOT_A]).await;
    for bad in [
        "browse:",
        "browse:-1",
        "browse:01",
        "browse:1000",
        "browse:x",
        "browse",
        "Browse:0",
        "home",
    ] {
        for route in ["ls", "file"] {
            let resp = get(st.addr, route, &format!("?root={bad}&path=a"))
                .send()
                .await
                .unwrap();
            let (status, urn) = problem_type(resp).await;
            assert_eq!(
                (status, urn.as_str()),
                (400, "urn:kb:errors:bad-request"),
                "{route} {bad}"
            );
        }
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_browse_request_carries_the_configured_list_and_only_a_browse_request_does() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("notes.txt", b"hello".to_vec());
    fake.script.lock().unwrap().ls = Some(listing());
    let st = boot(&fake.socket, &[ROOT_A, ROOT_B]).await;

    let resp = get(st.addr, "ls", "?root=browse:1&path=")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let resp = get(st.addr, "file", "?root=browse:0&path=notes.txt")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(resp.bytes().await.unwrap().as_ref(), b"hello");
    let ls = fake.requests("fs_ls");
    assert_eq!(ls[0]["root"], "browse:1");
    assert_eq!(ls[0]["browse_roots"], serde_json::json!([ROOT_A, ROOT_B]));
    let gets = fake.requests("fs_get");
    assert_eq!(gets[0]["root"], "browse:0");
    assert_eq!(gets[0]["browse_roots"], serde_json::json!([ROOT_A, ROOT_B]));

    // cwd and up requests never carry the field, so an older runner still
    // serves them.
    for root in ["cwd", "up"] {
        let resp = get(st.addr, "ls", &format!("?root={root}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
    }
    for req in fake.requests("fs_ls").iter().skip(1) {
        assert!(req.get("browse_roots").is_none(), "{req}");
    }
}

#[tokio::test]
async fn the_listing_carries_basename_labels_only_and_omits_them_when_none_are_configured() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.script.lock().unwrap().ls = Some(serde_json::json!({
        "root": "cwd", "dir": "", "entries": [], "truncated": false, "skipped": 0
    }));
    let st = boot(&fake.socket, &[ROOT_A, ROOT_B]).await;
    let got: serde_json::Value = get(st.addr, "ls", "")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let labels = got["browse_roots"].as_array().expect("labels present");
    assert_eq!(labels.len(), 2);
    assert_eq!(
        labels[0],
        serde_json::json!({"index": 0, "label": "reports"})
    );
    assert_eq!(
        labels[1],
        serde_json::json!({"index": 1, "label": "Data Files"})
    );
    for l in labels {
        assert!(!l["label"].as_str().unwrap().contains('/'), "{l}");
    }
    let wire = got.to_string();
    assert!(
        !wire.contains("/srv/"),
        "no absolute path of a root reaches the browser: {wire}"
    );

    // Nothing configured: the field is absent and the answer is the runner's.
    let tmp2 = tempfile::tempdir().unwrap();
    let fake2 = spawn_fake(tmp2.path());
    let plain = serde_json::json!({
        "root": "cwd", "dir": "", "entries": [], "truncated": false, "skipped": 0
    });
    fake2.script.lock().unwrap().ls = Some(plain.clone());
    let st2 = boot(&fake2.socket, &[]).await;
    let got2: serde_json::Value = get(st2.addr, "ls", "")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(got2, plain);
    assert!(got2.get("browse_roots").is_none());
}

#[tokio::test]
async fn denied_and_unknown_root_runner_codes_map_to_403_and_404() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake.socket, &[ROOT_A]).await;
    for (code, status, urn) in [
        ("denied", 403u16, "urn:kb:errors:terminal-denied"),
        ("unknown-root", 404, "urn:kb:errors:terminal-unknown-root"),
        ("outside-root", 403, "urn:kb:errors:terminal-outside-root"),
    ] {
        fake.script
            .lock()
            .unwrap()
            .errs
            .insert(".env".to_string(), code.to_string());
        for route in ["ls", "file"] {
            let resp = get(st.addr, route, "?root=browse:0&path=.env")
                .send()
                .await
                .unwrap();
            assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");
            let (got_status, got_urn) = problem_type(resp).await;
            assert_eq!(
                (got_status, got_urn.as_str()),
                (status, urn),
                "{route} {code}"
            );
        }
    }
}

#[tokio::test]
async fn a_runner_that_rejects_the_field_is_501_too_old_only_when_roots_were_sent() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    // An old runner answers `bad-request` to the unknown `browse_roots` field
    // (serde's wording), or to a `browse:<n>` root (the old Root::parse text).
    fake.script.lock().unwrap().errs.insert(
        "p".to_string(),
        "bad-request|unknown field `browse_roots`, expected one of `id`, `root`, `path`"
            .to_string(),
    );
    fake.script.lock().unwrap().errs.insert(
        "q".to_string(),
        "bad-request|root must be `cwd` or `up`".to_string(),
    );
    let st = boot(&fake.socket, &[ROOT_A]).await;
    for route in ["ls", "file"] {
        let resp = get(st.addr, route, "?root=browse:0&path=p")
            .send()
            .await
            .unwrap();
        let (status, urn) = problem_type(resp).await;
        assert_eq!(
            (status, urn.as_str()),
            (501, "urn:kb:errors:terminal-runner-too-old"),
            "{route}"
        );
        // The same runner reply to a request that carried NO extra roots is
        // the ordinary 400, never a skew claim.
        let resp = get(st.addr, route, "?root=cwd&path=p")
            .send()
            .await
            .unwrap();
        let (status, urn) = problem_type(resp).await;
        assert_eq!(
            (status, urn.as_str()),
            (400, "urn:kb:errors:bad-request"),
            "{route} cwd"
        );
    }
    let resp = get(st.addr, "ls", "?root=browse:0&path=q")
        .send()
        .await
        .unwrap();
    assert_eq!(
        problem_type(resp).await,
        (501, "urn:kb:errors:terminal-runner-too-old".to_string())
    );
    // The detail tells the operator what to do.
    let resp = get(st.addr, "ls", "?root=browse:0&path=p")
        .send()
        .await
        .unwrap();
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["detail"], "update kb-termd");
}

#[tokio::test]
async fn an_unrelated_bad_request_is_a_400_with_the_runners_message_even_when_roots_were_sent() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.script.lock().unwrap().errs.insert(
        "p".to_string(),
        "bad-request|path contains a NUL byte".to_string(),
    );
    // The CURRENT wording of the root grammar is not the old runner's.
    fake.script.lock().unwrap().errs.insert(
        "q".to_string(),
        "bad-request|root must be `cwd`, `up` or `browse:<n>`".to_string(),
    );
    let st = boot(&fake.socket, &[ROOT_A]).await;
    for route in ["ls", "file"] {
        for (path, detail) in [
            ("p", "path contains a NUL byte"),
            ("q", "root must be `cwd`, `up` or `browse:<n>`"),
        ] {
            let resp = get(st.addr, route, &format!("?root=browse:0&path={path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status().as_u16(), 400, "{route} {path}");
            let v: serde_json::Value = resp.json().await.unwrap();
            assert_eq!(v["type"], "urn:kb:errors:bad-request", "{route} {path}");
            assert!(
                v["detail"].as_str().unwrap_or_default().contains(detail),
                "{route} {path}: {v}"
            );
        }
    }
}

#[tokio::test]
async fn a_chunk_after_the_first_keeps_sending_the_list_so_a_long_download_stays_in_the_root() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let data: Vec<u8> = (0..(9 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
    fake.add_file("big.bin", data.clone());
    let st = boot(&fake.socket, &[ROOT_A]).await;
    let resp = get(st.addr, "file", "?root=browse:0&path=big.bin")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(resp.bytes().await.unwrap().len(), data.len());
    let gets = fake.requests("fs_get");
    assert!(gets.len() >= 2, "{} chunk requests", gets.len());
    for g in gets {
        assert_eq!(g["root"], "browse:0");
        assert_eq!(g["browse_roots"], serde_json::json!([ROOT_A]));
    }
}
