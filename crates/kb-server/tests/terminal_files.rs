//! `POST /api/terms/{id}/files` (FXUP) over the REAL router with a FAKE
//! stateful unix runner that speaks the chunked upload ops, plus the
//! artifact-origin refusal of stored `.kbblob` originals.
//!
//! The fake records every op (and per-append body sizes), reassembles the
//! appended bytes and answers a scripted `upload_commit`, so "the relay
//! never held more than one chunk", "abort was sent" and "the runner was
//! never dialled" are observable assertions. Every payload is generated
//! here (synthetic filler).

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalFilesSection, TerminalSection,
    UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use sha2::Digest;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

const TERM_ID: &str = "abcd1234";
/// The terminal's working folder and pane process, as `list` tells them.
const CWD: &str = "/work/proj";
const PANE_PID: i64 = 4242;
const SID: &str = "0a1b2c3d-0000-4000-8000-000000000000";
const MIB: usize = 1024 * 1024;
/// The caps spelled out here on purpose: a change to either constant must
/// fail this file, not silently follow.
const FILE_CAP: usize = 32 * MIB;
const CHUNK: usize = 8 * MIB;
const UPLOAD_TOKEN: &str = "0123456789abcdef0123456789abcdef";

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

#[derive(Clone, Debug)]
struct Ev {
    op: String,
    line: serde_json::Value,
    body_len: usize,
}

#[derive(Default)]
struct Script {
    data: Vec<u8>,
    declared_mime: String,
    name: String,
    /// `begin` answers `err` with this runner code.
    begin_err: Option<String>,
    /// The message beside `begin_err`.
    begin_msg: String,
    /// `commit` answers `err` with this runner code and message.
    commit_err: Option<(String, String)>,
    /// The type the fake says it found in the bytes; without one the commit
    /// echoes the declared type.
    sniffed_mime: Option<String>,
    /// The nth (0-based) `append` answers `err`.
    fail_append_at: Option<usize>,
    appends: usize,
    /// The `kind` the commit reports.
    kind: String,
    /// `list` answers the one terminal, running this harness.
    list_harness: Option<String>,
    /// `upload_remove` answers `err` with this runner code and message.
    remove_err: Option<(String, String)>,
    /// The files with the same bytes that `upload_remove` says are left.
    remove_same: Vec<String>,
    /// `upload_remove` answers only after this was notified.
    remove_hold: Option<Arc<tokio::sync::Notify>>,
    /// What `ping` says this runner can do.
    capabilities: Vec<String>,
}

struct Fake {
    conns: Arc<AtomicUsize>,
    events: Arc<Mutex<Vec<Ev>>>,
    script: Arc<Mutex<Script>>,
    socket: std::path::PathBuf,
}

impl Fake {
    fn ops(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.op.clone())
            .collect()
    }

    fn appends(&self) -> Vec<(u64, u64)> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.op == "upload_append")
            .map(|e| {
                (
                    e.line["offset"].as_u64().unwrap(),
                    e.line["len"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    fn has_op(&self, op: &str) -> bool {
        self.ops().iter().any(|o| o == op)
    }
}

fn err_line(code: &str, message: &str) -> String {
    serde_json::json!({ "status": "err", "code": code, "message": message }).to_string()
}

fn spawn_fake(dir: &std::path::Path) -> Fake {
    let sock = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let events: Arc<Mutex<Vec<Ev>>> = Arc::new(Mutex::new(Vec::new()));
    let script = Arc::new(Mutex::new(Script {
        kind: "pdf".to_string(),
        ..Default::default()
    }));
    let (c, e, s) = (conns.clone(), events.clone(), script.clone());
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => return,
            };
            c.fetch_add(1, Ordering::SeqCst);
            let (e, s) = (e.clone(), s.clone());
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let parsed: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                let op = parsed["op"].as_str().unwrap_or_default().to_string();
                let mut body = Vec::new();
                if op == "upload_append" {
                    let len = parsed["len"].as_u64().unwrap_or(0) as usize;
                    body = vec![0u8; len];
                    let read = tokio::time::timeout(
                        std::time::Duration::from_secs(30),
                        reader.read_exact(&mut body),
                    )
                    .await;
                    if !matches!(read, Ok(Ok(_))) {
                        return;
                    }
                }
                e.lock().unwrap().push(Ev {
                    op: op.clone(),
                    line: parsed.clone(),
                    body_len: body.len(),
                });
                let hold = s.lock().unwrap().remove_hold.clone();
                if let Some(hold) = hold.filter(|_| op == "upload_remove") {
                    hold.notified().await;
                }
                let reply = {
                    let mut sc = s.lock().unwrap();
                    match op.as_str() {
                        "upload_begin" => {
                            sc.data.clear();
                            sc.appends = 0;
                            sc.name = parsed["name"].as_str().unwrap_or_default().to_string();
                            sc.declared_mime =
                                parsed["mime"].as_str().unwrap_or_default().to_string();
                            if let Some(code) = sc.begin_err.clone() {
                                err_line(&code, &sc.begin_msg)
                            } else {
                                format!(
                                    "{{\"status\":\"ok\",\"data\":{{\"upload\":\"{UPLOAD_TOKEN}\",\"chunk_max\":{CHUNK}}}}}"
                                )
                            }
                        }
                        "upload_append" => {
                            let n = sc.appends;
                            sc.appends += 1;
                            if sc.fail_append_at == Some(n) {
                                "{\"status\":\"err\",\"code\":\"io-error\",\"message\":\"disk\"}"
                                    .to_string()
                            } else {
                                assert_eq!(
                                    parsed["offset"].as_u64().unwrap() as usize,
                                    sc.data.len(),
                                    "append offset must equal the bytes received so far"
                                );
                                sc.data.extend_from_slice(&body);
                                format!(
                                    "{{\"status\":\"ok\",\"data\":{{\"received\":{}}}}}",
                                    sc.data.len()
                                )
                            }
                        }
                        "upload_commit" if sc.commit_err.is_some() => {
                            let (code, message) = sc.commit_err.clone().unwrap_or_default();
                            err_line(&code, &message)
                        }
                        "upload_commit" => {
                            let sha = hex::encode(sha2::Sha256::digest(&sc.data));
                            format!(
                                "{{\"status\":\"ok\",\"data\":{{\"path\":\"/run/s/{TERM_ID}/up/{}-f.bin\",\"bytes\":{},\"mime\":\"{}\",\"kind\":\"{}\",\"sha256\":\"{sha}\",\"name\":\"{}-f.bin\"}}}}",
                                &sha[..12],
                                sc.data.len(),
                                sc.sniffed_mime.as_ref().unwrap_or(&sc.declared_mime),
                                sc.kind,
                                &sha[..12]
                            )
                        }
                        "list" if sc.list_harness.is_some() => {
                            let entry = common::fake_runner::term_entry(
                                TERM_ID,
                                CWD,
                                PANE_PID,
                                sc.list_harness.as_deref().unwrap_or_default(),
                            );
                            serde_json::json!({ "status": "ok", "data": [entry] }).to_string()
                        }
                        "upload_remove" => match sc.remove_err.clone() {
                            Some((code, message)) => err_line(&code, &message),
                            None => serde_json::json!({ "status": "ok", "data": {
                                "name": parsed["name"], "bytes": 1, "same": sc.remove_same,
                            } })
                            .to_string(),
                        },
                        "ping" => serde_json::json!({ "status": "ok", "data": {
                            "pong": true, "capabilities": sc.capabilities,
                        } })
                        .to_string(),
                        _ => "{\"status\":\"ok\",\"data\":{}}".to_string(),
                    }
                };
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    Fake {
        conns,
        events,
        script,
        socket: sock,
    }
}

struct Stack {
    _tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
    /// The files corpus source root, when one is configured.
    files_root: Option<std::path::PathBuf>,
    /// The daemon's cache dir (the private upload spool lives beneath it).
    cache: std::path::PathBuf,
}

async fn boot(fake: &Fake, files: bool, prep: impl FnOnce(&std::path::Path)) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let files_root = tmp.path().join("files-corpus");
    std::fs::create_dir_all(&files_root).unwrap();
    std::fs::write(files_root.join("seed.md"), "# files seed\n\nx\n").unwrap();
    prep(&files_root);
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
    kb_map.insert(
        KbName::new("files").unwrap(),
        kb_section(files_root.clone()),
    );
    let terminal = TerminalSection {
        enabled: Some(true),
        runner_socket: Some(fake.socket.clone()),
        files: files.then(|| TerminalFilesSection {
            kb: Some("files".to_string()),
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
    let cache = paths.cache.clone();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    Stack {
        _tmp: tmp,
        addr,
        files_root: files.then_some(files_root),
        cache,
    }
}

fn files_req(addr: std::net::SocketAddr, query: &str, body: Vec<u8>) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("http://{addr}/api/terms/{TERM_ID}/files{query}"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .body(body)
}

/// Synthetic filler that is not a repeat of one byte (so a mis-ordered
/// chunk cannot reassemble identically).
fn filler(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(31).wrapping_add(i >> 8)) as u8)
        .collect()
}

/// One raw HTTP/1.1 POST over a TCP socket: the caller controls the headers
/// and sends fewer or more body bytes than it declares.
async fn raw_post(
    addr: std::net::SocketAddr,
    query: &str,
    headers: &[String],
    body: &[u8],
) -> String {
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut head = format!(
        "POST /api/terms/{TERM_ID}/files{query} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nx-kb-intent: terminal\r\nConnection: close\r\n"
    );
    for h in headers {
        head.push_str(h);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes()).await.unwrap();
    let _ = s.write_all(body).await;
    let _ = s.shutdown().await;
    let mut out = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).into_owned()
}

async fn wait_for_op(fake: &Fake, op: &str) {
    for _ in 0..100 {
        if fake.has_op(op) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("runner never saw `{op}`; saw {:?}", fake.ops());
}

// ---------------------------------------------------------------- relay

#[tokio::test]
async fn a_20_mib_pdf_streams_as_8_8_4_chunks_and_reassembles_byte_identical() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, false, |_| {}).await;
    let data = filler(20 * MIB);
    let resp = files_req(st.addr, "?name=Report%20Q3.pdf", data.clone())
        .header("Content-Type", "application/pdf")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers().get("content-type").unwrap(),
        "application/json"
    );
    assert_eq!(
        resp.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");
    let v: serde_json::Value = resp.json().await.unwrap();
    let ops = fake.ops();
    assert_eq!(ops.first().map(String::as_str), Some("upload_begin"));
    assert_eq!(ops.last().map(String::as_str), Some("upload_commit"));
    assert_eq!(
        fake.appends(),
        vec![
            (0, CHUNK as u64),
            (CHUNK as u64, CHUNK as u64),
            (2 * CHUNK as u64, 4 * MIB as u64)
        ]
    );
    {
        let ev = fake.events.lock().unwrap();
        assert_eq!(ev[0].line["size"].as_u64().unwrap(), 20 * MIB as u64);
        assert_eq!(ev[0].line["name"], "Report Q3.pdf");
        assert_eq!(ev[0].line["mime"], "application/pdf");
        let max = ev.iter().map(|e| e.body_len).max().unwrap();
        assert!(max <= CHUNK, "no relay body above one chunk, saw {max}");
    }
    assert_eq!(fake.script.lock().unwrap().data, data, "byte-identical");
    assert_eq!(v["bytes"].as_u64().unwrap(), 20 * MIB as u64);
    assert_eq!(v["kind"], "pdf");
    assert!(
        v["mime"].is_null(),
        "the declared mime is never echoed: {v}"
    );
    assert!(v["path"]
        .as_str()
        .unwrap()
        .starts_with("/run/s/abcd1234/up/"));
    assert_eq!(v["kb"]["status"], "skipped");
    assert_eq!(v["kb"]["reason"], "not-configured");
}

#[tokio::test]
async fn an_image_answers_the_runner_sniffed_mime_and_never_the_declared_one() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    {
        let mut sc = fake.script.lock().unwrap();
        sc.kind = "image".to_string();
        sc.sniffed_mime = Some("image/webp".to_string());
    }
    let st = boot(&fake, false, |_| {}).await;
    // A WebP saved as `.png`: the browser says PNG, the bytes say WebP.
    let resp = files_req(st.addr, "?name=a.png", filler(64))
        .header("Content-Type", "image/png")
        .send()
        .await
        .unwrap();
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["mime"], "image/webp");
    // A hostile declared type on a non-image is never echoed.
    let tmp2 = tempfile::tempdir().unwrap();
    let fake2 = spawn_fake(tmp2.path());
    let st2 = boot(&fake2, false, |_| {}).await;
    let resp = files_req(st2.addr, "?name=a.bin", filler(64))
        .header("Content-Type", "text/html")
        .send()
        .await
        .unwrap();
    let v: serde_json::Value = resp.json().await.unwrap();
    assert!(v["mime"].is_null(), "{v}");
}

#[tokio::test]
async fn a_declared_picture_reaches_the_runner_as_octet_stream_and_text_as_it_is() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, false, |_| {}).await;
    for (name, declared, relayed) in [
        ("a.svg", "image/svg+xml", "application/octet-stream"),
        ("a.heic", "image/heic", "application/octet-stream"),
        ("a.jpg", "image/jpeg", "application/octet-stream"),
        ("a.txt", "text/plain", "text/plain"),
    ] {
        fake.events.lock().unwrap().clear();
        let resp = files_req(st.addr, &format!("?name={name}"), filler(64))
            .header("Content-Type", declared)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200, "{declared}");
        let ev = fake.events.lock().unwrap();
        assert_eq!(ev[0].op, "upload_begin");
        assert_eq!(ev[0].line["mime"], relayed, "{declared}");
    }
}

#[tokio::test]
async fn size_boundaries_cap_and_cap_plus_one() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, false, |_| {}).await;

    // Exactly 32 MiB is accepted (four full chunks).
    let resp = files_req(st.addr, "?name=big.bin", vec![7u8; FILE_CAP])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(fake.appends().len(), 4);
    let before = fake.conns.load(Ordering::SeqCst);

    // 32 MiB + 1: 413 before any body byte is read, runner not dialled.
    let out = raw_post(
        st.addr,
        "?name=big.bin",
        &[format!("Content-Length: {}", FILE_CAP + 1)],
        b"",
    )
    .await;
    assert!(out.starts_with("HTTP/1.1 413"), "{out}");
    assert!(out.contains("payload-too-large"), "{out}");
    assert_eq!(fake.conns.load(Ordering::SeqCst), before);

    // Zero bytes and a missing Content-Length are 400.
    let resp = files_req(st.addr, "?name=z.bin", Vec::new())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    let out = raw_post(
        st.addr,
        "?name=z.bin",
        &["Transfer-Encoding: chunked".to_string()],
        b"5\r\nhello\r\n0\r\n\r\n",
    )
    .await;
    assert!(out.starts_with("HTTP/1.1 400"), "{out}");
    assert!(out.contains("length required"), "{out}");
    assert_eq!(fake.conns.load(Ordering::SeqCst), before);
}

#[tokio::test]
async fn one_chunk_versus_two_at_the_8_mib_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, false, |_| {}).await;
    let resp = files_req(st.addr, "?name=a.bin", filler(CHUNK))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(fake.appends(), vec![(0, CHUNK as u64)]);
    fake.events.lock().unwrap().clear();
    *fake.script.lock().unwrap() = Script {
        kind: "pdf".to_string(),
        ..Default::default()
    };
    let resp = files_req(st.addr, "?name=a.bin", filler(CHUNK + 1))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(fake.appends(), vec![(0, CHUNK as u64), (CHUNK as u64, 1)]);
}

#[tokio::test]
async fn query_validation_is_a_400_and_never_dials_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, false, |_| {}).await;
    let long = "x".repeat(256);
    for q in [
        "".to_string(),
        "?name=".to_string(),
        format!("?name={long}"),
        "?name=a%00b".to_string(),
        "?name=a.bin&index=2".to_string(),
        "?name=a.bin&keep=2".to_string(),
        "?name=a.bin&keep=".to_string(),
    ] {
        let resp = files_req(st.addr, &q, filler(16)).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{q}");
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

// -------------------------------------------------------------- failures

#[tokio::test]
async fn the_runner_up_quota_refusal_is_a_413_with_its_own_urn() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.script.lock().unwrap().begin_err = Some("too-large".to_string());
    let st = boot(&fake, false, |_| {}).await;
    let resp = files_req(st.addr, "?name=a.bin", filler(1024))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 413);
    let text = resp.text().await.unwrap();
    assert!(
        text.contains("urn:kb:errors:terminal-upload-quota"),
        "{text}"
    );
    assert!(!fake.has_op("upload_append"));
}

/// Boot with `script` applied, upload one small file, answer the problem.
async fn refused_upload(script: impl FnOnce(&mut Script)) -> (u16, serde_json::Value, Fake) {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    script(&mut fake.script.lock().unwrap());
    let st = boot(&fake, false, |_| {}).await;
    let resp = files_req(st.addr, "?name=a.bin", filler(2048))
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    (status, resp.json().await.unwrap(), fake)
}

#[tokio::test]
async fn a_begin_refusal_says_which_limit_the_runner_met() {
    let open = "at most 4 uploads may be open at once";
    let (status, v, _) = refused_upload(|sc| {
        sc.begin_err = Some("too-large".to_string());
        sc.begin_msg = open.to_string();
    })
    .await;
    assert_eq!(status, 413);
    assert_eq!(v["type"], "urn:kb:errors:terminal-upload-quota");
    assert_eq!(v["detail"], open);
}

#[tokio::test]
async fn a_full_file_count_at_commit_is_the_quota_and_never_the_file_size() {
    let full = "upload quota reached: at most 256 files and 128 MiB per session";
    let (status, v, fake) = refused_upload(|sc| {
        sc.commit_err = Some(("too-large".to_string(), full.to_string()));
    })
    .await;
    assert_eq!(status, 413);
    assert_eq!(v["type"], "urn:kb:errors:terminal-upload-quota");
    assert_eq!(v["detail"], full);
    assert!(fake.has_op("upload_abort"), "{:?}", fake.ops());

    // A message that names a path, or none at all: the fixed words.
    for message in ["no room in /run/synthetic/up", ""] {
        let (status, v, _) = refused_upload(|sc| {
            sc.commit_err = Some(("too-large".to_string(), message.to_string()));
        })
        .await;
        assert_eq!(status, 413);
        assert_eq!(v["type"], "urn:kb:errors:terminal-upload-quota");
        assert_eq!(v["detail"], "the terminal's upload area is full");
    }

    // Any other code at commit keeps its own answer.
    let (status, _, _) = refused_upload(|sc| {
        sc.commit_err = Some(("not-found".to_string(), "no such upload".to_string()));
    })
    .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn a_runner_failure_mid_append_aborts_the_upload() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.script.lock().unwrap().fail_append_at = Some(1);
    let st = boot(&fake, false, |_| {}).await;
    let resp = files_req(st.addr, "?name=a.bin", filler(20 * MIB))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 502);
    assert!(fake.has_op("upload_abort"), "{:?}", fake.ops());
    assert!(!fake.has_op("upload_commit"));
}

#[tokio::test]
async fn a_short_body_aborts_and_stores_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |_| {}).await;
    let out = raw_post(
        st.addr,
        "?name=a.bin",
        &["Content-Length: 100000".to_string()],
        &filler(10),
    )
    .await;
    // The connection may be torn down before a response is written; when one
    // arrives it is a 400.
    if !out.is_empty() {
        assert!(out.starts_with("HTTP/1.1 400"), "{out}");
    }
    wait_for_op(&fake, "upload_abort").await;
    assert!(!fake.has_op("upload_commit"));
    let root = st.files_root.unwrap();
    let mut blobs = 0;
    for e in walk(&root) {
        if e.extension().and_then(|x| x.to_str()) == Some("kbblob") {
            blobs += 1;
        }
    }
    assert_eq!(blobs, 0, "nothing stored in kb");
}

#[tokio::test]
async fn a_runner_that_is_down_answers_503_without_hanging() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, false, |_| {}).await;
    std::fs::remove_file(&fake.socket).unwrap();
    let resp = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        files_req(st.addr, "?name=a.bin", filler(1024)).send(),
    )
    .await
    .expect("must not hang")
    .unwrap();
    assert_eq!(resp.status().as_u16(), 503);
    let text = resp.text().await.unwrap();
    assert!(text.contains("runner-unavailable"), "{text}");
}

// ----------------------------------------------------------------- kb keep

fn walk(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

#[tokio::test]
async fn a_configured_files_kb_receives_the_blob_and_a_metadata_only_stub() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |_| {}).await;
    let data = filler(300_000);
    let resp = files_req(st.addr, "?name=Report%20Q3.pdf", data.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["kb"]["status"], "stored", "{v}");
    assert_eq!(v["kb"]["created"], true);
    let root = st.files_root.unwrap();
    let stub_rel = v["kb"]["stub_rel"].as_str().unwrap();
    let id = v["kb"]["id"].as_str().unwrap();
    assert!(!id.is_empty());
    // `<yyyy>/<mm>/<term id>/<stub>.html`
    let parts: Vec<&str> = stub_rel.split('/').collect();
    assert_eq!(parts.len(), 4, "{stub_rel}");
    assert_eq!(parts[2], TERM_ID);
    let stub = std::fs::read_to_string(root.join(stub_rel)).unwrap();
    assert!(!stub.contains("<pre id=\"content\">"), "metadata only");
    let blob = walk(&root.join(parts[0]).join(parts[1]).join(parts[2]))
        .into_iter()
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("kbblob"))
        .expect("a .kbblob beside the stub");
    assert_eq!(std::fs::read(blob).unwrap(), data);
}

#[tokio::test]
async fn keep_zero_stores_nothing_in_kb_and_keep_one_stores_as_before() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |_| {}).await;
    let root = st.files_root.clone().unwrap();
    let blobs = || {
        walk(&root)
            .into_iter()
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("kbblob"))
            .count()
    };
    let resp = files_req(st.addr, "?name=a.png&keep=0", filler(4096))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["kb"]["status"], "skipped", "{v}");
    assert_eq!(v["kb"]["reason"], "not-asked");
    assert!(v["path"].as_str().unwrap().contains("/up/"));
    assert_eq!(blobs(), 0, "no copy in the files corpus");
    // The spool dir is made by the first spool, so none was ever opened.
    assert!(!st.cache.join("term-upload-spool").exists());

    let resp = files_req(st.addr, "?name=a.png&keep=1", filler(4096))
        .send()
        .await
        .unwrap();
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["kb"]["status"], "stored", "{v}");
    assert_eq!(blobs(), 1);
    assert!(st.cache.join("term-upload-spool").exists());
}

#[tokio::test]
async fn index_one_inlines_text_escaped_and_index_zero_does_not() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |_| {}).await;
    let root = st.files_root.clone().unwrap();
    let text = b"<b>hi</b> & notes\n".to_vec();
    for (q, inlined) in [
        ("?name=notes.txt&index=1", true),
        ("?name=other.txt", false),
    ] {
        *fake.script.lock().unwrap() = Script {
            kind: "text".to_string(),
            ..Default::default()
        };
        let mut body = text.clone();
        if !inlined {
            body.extend_from_slice(b"different\n");
        }
        let resp = files_req(st.addr, q, body)
            .header("Content-Type", "text/plain")
            .send()
            .await
            .unwrap();
        let v: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(v["kb"]["status"], "stored", "{v}");
        assert_eq!(v["kb"]["inlined"], inlined, "{v}");
        let stub =
            std::fs::read_to_string(root.join(v["kb"]["stub_rel"].as_str().unwrap())).unwrap();
        assert_eq!(stub.contains("<pre id=\"content\">"), inlined);
        if inlined {
            assert!(stub.contains("&lt;b&gt;hi&lt;/b&gt; &amp; notes"), "{stub}");
            assert!(!stub.contains("<b>hi</b>"), "escaped, never raw: {stub}");
        }
    }
}

#[tokio::test]
async fn a_full_files_corpus_skips_with_quota_and_the_upload_still_succeeds() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |root| {
        // A sparse 2 GiB original fills the corpus quota without disk use.
        let f = std::fs::File::create(root.join("filler.kbblob")).unwrap();
        f.set_len(kb_core::filestore::FILES_QUOTA_BYTES).unwrap();
    })
    .await;
    let resp = files_req(st.addr, "?name=a.bin", filler(4096))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["kb"]["status"], "skipped", "{v}");
    assert_eq!(v["kb"]["reason"], "quota");
    assert!(v["path"].as_str().unwrap().contains("/up/"));
}

#[tokio::test]
async fn an_unwritable_files_corpus_fails_io_and_the_upload_still_succeeds() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |root| {
        // A regular file where the `<yyyy>` directory must go.
        let year = chrono::Utc::now().format("%Y").to_string();
        std::fs::write(root.join(year), b"in the way").unwrap();
    })
    .await;
    let resp = files_req(st.addr, "?name=a.bin", filler(4096))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["kb"]["status"], "failed", "{v}");
    assert_eq!(v["kb"]["reason"], "io");
    assert!(v["path"].as_str().unwrap().contains("/up/"));
}

// --------------------------------------------- artifact origin refusal

#[tokio::test]
async fn a_kbblob_is_never_served_on_an_artifact_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |root| {
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(
            root.join("a/x.html"),
            "<!doctype html><html><head><title>x</title></head><body><h1>x page</h1></body></html>",
        )
        .unwrap();
        std::fs::write(root.join("a/x.css"), "body{}").unwrap();
        std::fs::write(root.join("a/x.pdf.kbblob"), b"%PDF-fake").unwrap();
        std::fs::write(root.join("c.kbblob"), b"root blob").unwrap();
        std::fs::write(root.join("a/b/Y.KBBLOB"), b"upper blob").unwrap();
    })
    .await;
    common::wait_docs_listed(st.addr, "files", 2).await;
    let docs: Vec<serde_json::Value> =
        reqwest::get(format!("http://{}/api/kb/files/docs?limit=20", st.addr))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    let x = docs
        .iter()
        .find(|d| {
            d["source_relative"].as_str() == Some("a/x.html")
                || d["path"].as_str().is_some_and(|p| p.ends_with("a/x.html"))
        })
        .unwrap_or_else(|| panic!("a/x.html not listed: {docs:?}"));
    let id = x["id"].as_str().unwrap().to_string();
    let c = reqwest::Client::new();
    let get = |path: &'static str| {
        let c = c.clone();
        let id = id.clone();
        let addr = st.addr;
        async move {
            c.get(format!("http://{addr}{path}"))
                .header("Host", format!("files--{id}.artifacts.localhost"))
                .send()
                .await
                .unwrap()
        }
    };
    // Control: an ordinary sibling asset is still served.
    assert_eq!(get("/x.css").await.status().as_u16(), 200);
    // The sibling blob, the walk-up blob, and the upper-case extension.
    for p in ["/x.pdf.kbblob", "/c.kbblob", "/b/Y.KBBLOB"] {
        let resp = get(p).await;
        assert_eq!(resp.status().as_u16(), 404, "{p}");
        let text = resp.text().await.unwrap();
        assert!(!text.contains("PDF") && !text.contains("blob"), "{text}");
    }
    // A missing file answers the SAME 404 body (no existence oracle).
    let missing = get("/nope.kbblob").await;
    assert_eq!(missing.status().as_u16(), 404);
    assert_eq!(missing.text().await.unwrap(), "artifact not found");
}

// ---------------------------------------------- spool cleanup (FXSAVE carry)

/// Names of the files left in the private upload spool.
fn spool_leftovers(cache: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(cache.join("term-upload-spool"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// The spool is removed by a guard on drop; poll briefly so a handler
/// future that is dropped after the client went away has time to unwind.
async fn assert_spool_empty(cache: &std::path::Path, what: &str) {
    for _ in 0..50 {
        if spool_leftovers(cache).is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("{what}: spool not empty: {:?}", spool_leftovers(cache));
}

#[tokio::test]
async fn the_spool_is_empty_after_success_a_runner_error_and_a_client_disconnect() {
    // (a) success: the bytes were kept and the spool is gone.
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |_| {}).await;
    let resp = files_req(st.addr, "?name=a.bin", filler(3 * MIB))
        .send()
        .await
        .unwrap();
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["kb"]["status"], "stored", "{v}");
    assert_spool_empty(&st.cache, "after success").await;

    // (b) a runner error mid-stream.
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.script.lock().unwrap().fail_append_at = Some(1);
    let st = boot(&fake, true, |_| {}).await;
    let resp = files_req(st.addr, "?name=a.bin", filler(20 * MIB))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 502);
    assert_spool_empty(&st.cache, "after a runner error").await;

    // (c) the client disconnects after the first chunk (the handler is
    // dropped or errors mid-stream; either way the spool must go).
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |_| {}).await;
    {
        let mut s = tokio::net::TcpStream::connect(st.addr).await.unwrap();
        let head = format!(
            "POST /api/terms/{TERM_ID}/files?name=a.bin HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nx-kb-intent: terminal\r\nContent-Length: {}\r\n\r\n",
            st.addr,
            st.addr,
            20 * MIB
        );
        s.write_all(head.as_bytes()).await.unwrap();
        s.write_all(&filler(9 * MIB)).await.unwrap();
        wait_for_op(&fake, "upload_append").await;
        // Dropped here: the connection closes mid-body.
    }
    wait_for_op(&fake, "upload_abort").await;
    assert_spool_empty(&st.cache, "after a client disconnect").await;
}

// ------------------------------------------------- the session of a kept file

async fn terminal_get(addr: std::net::SocketAddr, path: &str) -> Option<serde_json::Value> {
    let resp = reqwest::Client::new()
        .get(format!("http://{addr}{path}"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .ok()?;
    if resp.status().as_u16() != 200 {
        return None;
    }
    resp.json().await.ok()
}

/// One `start` beat of `SID`. With `claim` it names the terminal and carries
/// the pane's pid (a verified binding); without, only the folder matches.
async fn beat(addr: std::net::SocketAddr, harness: &str, claim: bool) {
    // The daemon learns the pane's pid from the runner's `list`.
    assert!(terminal_get(addr, "/api/terms").await.is_some());
    let mut body = serde_json::json!({
        "v": 1, "session_id": SID, "harness": harness, "event": "start",
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": CWD, "detail": {},
    });
    if claim {
        body["pid"] = serde_json::json!(PANE_PID);
        body["term"] = serde_json::json!(TERM_ID);
    }
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/beat"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
}

/// Upload one file into the terminal and answer its row of the kept list.
async fn upload_and_list(st: &Stack) -> serde_json::Value {
    let resp = files_req(st.addr, "?name=note.txt", b"a kept note".to_vec())
        .send()
        .await
        .unwrap();
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["kb"]["status"], "stored", "{v}");
    let addr = st.addr;
    common::poll_until("the upload in the kept list", || async move {
        let v = terminal_get(addr, "/api/terms/files/kept").await?;
        v["items"].as_array()?.first().cloned()
    })
    .await
}

#[tokio::test]
async fn an_upload_records_the_verified_session_of_claude_and_of_omp() {
    for harness in ["claude", "omp"] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path());
        fake.script.lock().unwrap().list_harness = Some(harness.to_string());
        let st = boot(&fake, true, |_| {}).await;
        beat(st.addr, harness, true).await;
        let row = upload_and_list(&st).await;
        assert_eq!(row["session_id"], SID, "{harness}: {row}");
        assert_eq!(row["term_id"], TERM_ID);
    }
}

#[tokio::test]
async fn a_working_folder_guess_or_no_session_records_none() {
    for guessed in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path());
        fake.script.lock().unwrap().list_harness = Some("claude".to_string());
        let st = boot(&fake, true, |_| {}).await;
        if guessed {
            beat(st.addr, "claude", false).await;
            // The guess is there to be taken, and is not.
            let terms = terminal_get(st.addr, "/api/terms").await.unwrap();
            assert!(
                terms.to_string().contains("session_hint") && terms.to_string().contains(SID),
                "{terms}"
            );
        }
        let row = upload_and_list(&st).await;
        assert!(row.get("session_id").is_none(), "{guessed}: {row}");
    }
}

#[tokio::test]
async fn keep_0_stores_nothing_even_with_a_verified_session() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.script.lock().unwrap().list_harness = Some("claude".to_string());
    let st = boot(&fake, true, |_| {}).await;
    beat(st.addr, "claude", true).await;
    let resp = files_req(st.addr, "?name=note.txt&keep=0", b"not kept".to_vec())
        .send()
        .await
        .unwrap();
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["kb"]["reason"], "not-asked", "{v}");
    let root = st.files_root.as_ref().unwrap();
    // A kept file would lie under its year and month.
    let year = chrono::Utc::now().format("%Y").to_string();
    assert!(!root.join(year).exists(), "nothing was stored");
}

// ------------------------------------------------- deleting what was sent

async fn delete_file(addr: std::net::SocketAddr, name: &str) -> (u16, serde_json::Value) {
    let resp = reqwest::Client::new()
        .delete(format!("http://{addr}/api/terms/{TERM_ID}/files/{name}"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");
    (status, resp.json().await.unwrap())
}

/// The name the terminal has the file of [`upload_and_list`] under.
fn stored_note(ending: &str) -> String {
    let sha = hex::encode(sha2::Sha256::digest(b"a kept note"));
    format!("{}-note.{ending}", &sha[..12])
}

/// Every file of the terminal `term` in the files corpus.
fn copies(root: &std::path::Path, term: &str) -> Vec<std::path::PathBuf> {
    walk(root)
        .into_iter()
        .filter(|p| p.parent().is_some_and(|d| d.ends_with(term)))
        .collect()
}

#[tokio::test]
async fn deleting_a_sent_file_takes_its_copy_in_kb_and_nothing_else() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |root| {
        // The same bytes and name, sent to another terminal.
        kb_core::filestore::store_file(kb_core::filestore::StoreInput {
            source_root: root,
            term_id: "zz99",
            session_id: None,
            original_name: "note.txt",
            bytes: b"a kept note",
            tags: &[],
            index_content: false,
            scrub: None,
            now_unix: chrono::Utc::now().timestamp(),
            quota_bytes: 1 << 20,
        })
        .unwrap();
    })
    .await;
    upload_and_list(&st).await;
    let root = st.files_root.clone().unwrap();
    assert_eq!(copies(&root, TERM_ID).len(), 2, "the page and the original");
    let (status, v) = delete_file(st.addr, &stored_note("txt")).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        v,
        serde_json::json!({ "name": stored_note("txt"), "kb": "removed" })
    );
    {
        let events = fake.events.lock().unwrap();
        let sent = events.iter().find(|e| e.op == "upload_remove").unwrap();
        assert_eq!(sent.line["id"], TERM_ID);
        assert_eq!(sent.line["name"], stored_note("txt"));
    }
    assert!(copies(&root, TERM_ID).is_empty());
    assert_eq!(copies(&root, "zz99").len(), 2, "not this terminal's");
    let kept = terminal_get(st.addr, "/api/terms/files/kept")
        .await
        .unwrap();
    assert!(!kept.to_string().contains(TERM_ID), "{kept}");
}

#[tokio::test]
async fn the_copy_goes_too_when_the_client_leaves_before_the_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |_| {}).await;
    upload_and_list(&st).await;
    let hold = Arc::new(tokio::sync::Notify::new());
    fake.script.lock().unwrap().remove_hold = Some(hold.clone());
    let addr = st.addr;
    let asked = tokio::spawn(async move { delete_file(addr, &stored_note("txt")).await });
    wait_for_op(&fake, "upload_remove").await;
    asked.abort();
    // Time for the server to see that the connection is closed.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let root = st.files_root.clone().unwrap();
    assert_eq!(copies(&root, TERM_ID).len(), 2, "the runner comes first");
    hold.notify_one();
    common::poll_until("the copy to go", || {
        let left = copies(&root, TERM_ID).len();
        async move { (left == 0).then_some(()) }
    })
    .await;
}

#[tokio::test]
async fn a_file_without_a_copy_is_deleted_and_says_none() {
    for files in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path());
        let st = boot(&fake, files, |_| {}).await;
        let (status, v) = delete_file(st.addr, &stored_note("txt")).await;
        assert_eq!((status, &v["kb"]), (200, &serde_json::json!("none")), "{v}");
    }
}

#[tokio::test]
async fn a_copy_that_another_sent_file_shares_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |_| {}).await;
    upload_and_list(&st).await;
    fake.script.lock().unwrap().remove_same = vec![stored_note("md")];
    let (_, v) = delete_file(st.addr, &stored_note("txt")).await;
    assert_eq!(v["kb"], "needed", "{v}");
    let root = st.files_root.as_ref().unwrap();
    assert_eq!(copies(root, TERM_ID).len(), 2);
}

#[tokio::test]
async fn a_copy_with_a_comment_on_a_list_or_linked_from_a_document_stays() {
    for by in ["comment", "list", "link"] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path());
        let st = boot(&fake, true, |_| {}).await;
        let row = upload_and_list(&st).await;
        let id = row["id"].as_str().unwrap().to_string();
        let c = reqwest::Client::new();
        let api = format!("http://{}/api/kb", st.addr);
        match by {
            "comment" => {
                let resp = c
                    .post(format!("{api}/files/review/{id}/comments"))
                    .json(&serde_json::json!({
                        "body": "why?", "anchor": { "kind": "file" }, "author": "you",
                    }))
                    .send()
                    .await
                    .unwrap();
                assert!(resp.status().is_success(), "{}", resp.text().await.unwrap());
            }
            "list" => {
                let resp = c
                    .post(format!("{api}/files/lists"))
                    .json(&serde_json::json!({ "title": "To read" }))
                    .send()
                    .await
                    .unwrap();
                let list: serde_json::Value = resp.json().await.unwrap();
                let list = list["id"].as_str().unwrap();
                let resp = c
                    .post(format!("{api}/files/lists/{list}/entries"))
                    .json(&serde_json::json!({ "artifact_id": id }))
                    .send()
                    .await
                    .unwrap();
                assert!(resp.status().is_success(), "{}", resp.text().await.unwrap());
            }
            _ => {
                // The document lives in another corpus.
                std::fs::write(
                    st._tmp.path().join("corpus/plan.html"),
                    format!("<title>Plan</title><h1>Plan</h1><a href=\"/a/files/{id}\">note</a>"),
                )
                .unwrap();
                let (addr, id) = (st.addr, id.clone());
                common::poll_until("the link in the index", || {
                    let id = id.clone();
                    async move {
                        let url = format!("http://{addr}/api/kb/smoke/backlinks/{id}");
                        let text = reqwest::get(url).await.ok()?.text().await.ok()?;
                        text.contains("Plan").then_some(())
                    }
                })
                .await;
            }
        }
        let (_, v) = delete_file(st.addr, &stored_note("txt")).await;
        assert_eq!(v["kb"], "needed", "{by}: {v}");
        let root = st.files_root.as_ref().unwrap();
        assert_eq!(copies(root, TERM_ID).len(), 2, "{by}");
    }
}

#[tokio::test]
async fn a_refusal_of_the_runner_leaves_the_copy_in_kb() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true, |_| {}).await;
    upload_and_list(&st).await;
    let old = "bad request line: unknown variant `upload_remove`, expected one of `list`";
    for (code, message, status, urn) in [
        // A paused or ended terminal.
        ("not-found", "no session", 404, "terminal-not-found"),
        ("bad-request", old, 501, "terminal-runner-too-old"),
        ("bad-request", "no", 400, "bad-request"),
    ] {
        fake.script.lock().unwrap().remove_err = Some((code.into(), message.into()));
        let (got, v) = delete_file(st.addr, &stored_note("txt")).await;
        assert_eq!(got, status, "{v}");
        assert_eq!(v["type"], format!("urn:kb:errors:{urn}"));
        let root = st.files_root.as_ref().unwrap();
        assert_eq!(copies(root, TERM_ID).len(), 2, "{code}");
    }
}

#[tokio::test]
async fn the_list_says_whether_the_runner_can_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.script.lock().unwrap().list_harness = Some("omp".to_string());
    let st = boot(&fake, false, |_| {}).await;
    let v = terminal_get(st.addr, "/api/terms").await.unwrap();
    assert!(v.get("file_delete").is_none(), "{v}");
    fake.script.lock().unwrap().capabilities = vec!["file_delete".to_string()];
    let v = terminal_get(st.addr, "/api/terms").await.unwrap();
    assert_eq!(v["file_delete"], true, "{v}");
}
