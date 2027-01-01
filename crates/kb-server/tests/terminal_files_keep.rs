//! `POST /api/terms/{id}/files/keep` and `GET /api/terms/{id}/kept/{artifact_id}`
//! (FXSAVE) over the REAL router with a FAKE scripted unix runner that
//! speaks `fs_get` (a header line, then exactly `len` raw bytes) and a real
//! tempdir files corpus.
//!
//! The fake records every request, so "offsets 0/8Mi/16Mi", "the runner was
//! never dialled" and "the spool is empty afterwards" are observable. The
//! gate matrix rows live in `terms_gate.rs`. Every payload is synthetic.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalFilesSection, TerminalSection,
    UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use sha2::Digest;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const TERM_ID: &str = "abcd1234";
/// The terminal's working folder and pane process, as `list` tells them.
const CWD: &str = "/work/proj";
const PANE_PID: i64 = 4242;
const SID: &str = "0a1b2c3d-0000-4000-8000-000000000000";
const MIB: usize = 1024 * 1024;
/// The caps spelled out on purpose: a change to either constant must fail
/// this file, not silently follow.
const FILE_CAP: usize = 32 * MIB;
const CHUNK: usize = 8 * MIB;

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
    /// An `fs_get` at an offset >= this answers a different `size`.
    size_changes_from_offset: Option<u64>,
    /// An `fs_get` at an offset >= this never answers.
    stall_from_offset: Option<u64>,
}

#[derive(Default)]
struct Script {
    files: HashMap<String, FileSpec>,
    /// path -> runner error code.
    errs: HashMap<String, String>,
    /// `list` answers the one terminal, running this harness.
    list_harness: Option<String>,
}

struct Fake {
    conns: Arc<AtomicUsize>,
    reqs: Arc<Mutex<Vec<serde_json::Value>>>,
    script: Arc<Mutex<Script>>,
    socket: std::path::PathBuf,
}

impl Fake {
    fn fs_gets(&self, path: &str) -> Vec<u64> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["op"] == "fs_get" && r["path"] == path)
            .map(|r| r["offset"].as_u64().unwrap())
            .collect()
    }

    fn add_file(&self, path: &str, data: Vec<u8>) {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        self.add_named(path, &name, data);
    }

    fn add_named(&self, path: &str, name: &str, data: Vec<u8>) {
        self.script.lock().unwrap().files.insert(
            path.to_string(),
            FileSpec {
                name: name.to_string(),
                data: Arc::new(data),
                mtime: 1_700_000_000,
                ..Default::default()
            },
        );
    }

    fn edit(&self, path: &str, f: impl FnOnce(&mut FileSpec)) {
        f(self.script.lock().unwrap().files.get_mut(path).unwrap());
    }
}

fn err_line(code: &str) -> String {
    format!("{{\"status\":\"err\",\"code\":\"{code}\",\"message\":\"scripted {code}\"}}\n")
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
                let offset = parsed["offset"].as_u64().unwrap_or(0);
                let len = parsed["len"].as_u64().unwrap_or(0);
                let stall = s
                    .lock()
                    .unwrap()
                    .files
                    .get(&path)
                    .is_some_and(|f| f.stall_from_offset.is_some_and(|o| offset >= o));
                if stall {
                    tokio::time::sleep(std::time::Duration::from_secs(120)).await;
                    return;
                }
                let (head, body): (String, Vec<u8>) = {
                    let sc = s.lock().unwrap();
                    if let Some(h) = sc.list_harness.as_ref().filter(|_| parsed["op"] == "list") {
                        let entry = common::fake_runner::term_entry(TERM_ID, CWD, PANE_PID, h);
                        let line = serde_json::json!({ "status": "ok", "data": [entry] });
                        (format!("{line}\n"), Vec::new())
                    } else if let Some(code) = sc.errs.get(&path) {
                        (err_line(code), Vec::new())
                    } else if let Some(f) = sc.files.get(&path) {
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
                            let total_reported =
                                if f.size_changes_from_offset.is_some_and(|o| offset >= o) {
                                    total + 1
                                } else {
                                    total
                                };
                            (
                                format!(
                                    "{{\"status\":\"ok\",\"data\":{{\"size\":{total_reported},\"len\":{want},\"mtime_unix\":{mtime},\"name\":{name}}}}}\n"
                                ),
                                f.data[start..start + want].to_vec(),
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
    files_root: std::path::PathBuf,
    cache: std::path::PathBuf,
}

/// Boot the daemon against `socket`; the files corpus is `files` when set.
async fn boot_with(
    socket: &std::path::Path,
    files: bool,
    prep: impl FnOnce(&std::path::Path, &std::path::Path),
) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let files_root = tmp.path().join("files-corpus");
    std::fs::create_dir_all(&files_root).unwrap();
    std::fs::write(files_root.join("seed.md"), "# files seed\n\nx\n").unwrap();
    prep(&files_root, &source);
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
    kb_map.insert(
        KbName::new("files").unwrap(),
        kb_section(files_root.clone()),
    );
    let terminal = TerminalSection {
        enabled: Some(true),
        runner_socket: Some(socket.to_path_buf()),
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
        files_root,
        cache,
    }
}

async fn boot(fake: &Fake, files: bool) -> Stack {
    boot_with(&fake.socket, files, |_, _| {}).await
}

fn keep(addr: std::net::SocketAddr, body: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("http://{addr}/api/terms/{TERM_ID}/files/keep"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .header("content-type", "application/json")
        .body(body.to_string())
}

fn kept_get(addr: std::net::SocketAddr, artifact_id: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .get(format!(
            "http://{addr}/api/terms/{TERM_ID}/kept/{artifact_id}"
        ))
        .header("x-kb-intent", "terminal")
}

fn filler(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(31).wrapping_add(i >> 8)) as u8)
        .collect()
}

fn sha_hex(b: &[u8]) -> String {
    hex::encode(sha2::Sha256::digest(b))
}

async fn problem(resp: reqwest::Response) -> (u16, String) {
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

fn spool_leftovers(cache: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(cache.join("term-upload-spool"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

async fn assert_spool_empty(cache: &std::path::Path, what: &str) {
    for _ in 0..100 {
        if spool_leftovers(cache).is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("{what}: spool not empty: {:?}", spool_leftovers(cache));
}

/// Keep `path` and return the 200 answer.
async fn keep_ok(addr: std::net::SocketAddr, body: &str) -> serde_json::Value {
    let resp = keep(addr, body).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200, "{body}");
    assert_eq!(hdr(&resp, "x-content-type-options"), "nosniff");
    assert_eq!(hdr(&resp, "cache-control"), "no-store");
    resp.json().await.unwrap()
}

/// The id of the doc whose path ends with `suffix` in `kb` (polls: the
/// watcher indexes asynchronously).
async fn doc_id(addr: std::net::SocketAddr, kb: &str, suffix: &str) -> String {
    let suffix = suffix.to_string();
    let kb = kb.to_string();
    common::poll_until(&format!("doc {suffix} indexed in {kb}"), || {
        let (suffix, kb) = (suffix.clone(), kb.clone());
        async move {
            let docs: Vec<serde_json::Value> =
                reqwest::get(format!("http://{addr}/api/kb/{kb}/docs?limit=200"))
                    .await
                    .ok()?
                    .json()
                    .await
                    .ok()?;
            docs.iter()
                .find(|d| d["path"].as_str().is_some_and(|p| p.ends_with(&suffix)))
                .and_then(|d| d["id"].as_str().map(str::to_string))
        }
    })
    .await
}

/// GET the kept original, retrying a 404 until the stub is indexed.
async fn kept_ready(addr: std::net::SocketAddr, artifact_id: &str) -> reqwest::Response {
    let id = artifact_id.to_string();
    common::poll_until("the kept original readable", || {
        let id = id.clone();
        async move {
            let resp = kept_get(addr, &id).send().await.ok()?;
            (resp.status().as_u16() == 200).then_some(resp)
        }
    })
    .await
}

/// The `.kbblob` whose name starts with the first 12 hex of `sha`.
fn find_blob(root: &std::path::Path, sha: &str) -> std::path::PathBuf {
    fn walk(dir: &std::path::Path, sha: &str, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, sha, out);
            } else if p.extension().and_then(|x| x.to_str()) == Some("kbblob")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&sha[..12]))
            {
                out.push(p);
            }
        }
    }
    let mut v = Vec::new();
    walk(root, sha, &mut v);
    v.sort();
    v.pop().expect("a .kbblob")
}

// ------------------------------------------------------------------ keep

#[tokio::test]
async fn cap_is_kept_cap_plus_one_is_413_and_no_spool_is_left() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let data = filler(FILE_CAP);
    fake.add_file("big.bin", data.clone());
    fake.add_file("bigger.bin", filler(FILE_CAP + 1));
    let st = boot(&fake, true).await;

    let v = keep_ok(st.addr, r#"{"path":"big.bin"}"#).await;
    assert_eq!(v["kb"]["status"], "stored", "{v}");
    assert_eq!(v["bytes"].as_u64().unwrap(), FILE_CAP as u64);
    assert_eq!(v["sha256"], sha_hex(&data));
    assert_eq!(v["name"], "big.bin");
    assert!(v["kb"]["id"].as_str().is_some_and(|s| !s.is_empty()));
    let m = CHUNK as u64;
    assert_eq!(fake.fs_gets("big.bin"), vec![0, m, 2 * m, 3 * m]);
    assert_spool_empty(&st.cache, "after a 32 MiB keep").await;

    let resp = keep(st.addr, r#"{"path":"bigger.bin"}"#)
        .send()
        .await
        .unwrap();
    let (status, urn) = problem(resp).await;
    assert_eq!(status, 413);
    assert_eq!(urn, "urn:kb:errors:payload-too-large");
    assert_eq!(fake.fs_gets("bigger.bin"), vec![0], "refused on the head");
    assert_spool_empty(&st.cache, "after a 32 MiB + 1 refusal").await;
}

#[tokio::test]
async fn a_20_mib_file_is_pulled_as_three_chunks_at_running_offsets() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("d/twenty.bin", filler(20 * MIB));
    let st = boot(&fake, true).await;
    let v = keep_ok(st.addr, r#"{"path":"d/twenty.bin","root":"cwd"}"#).await;
    assert_eq!(v["kb"]["status"], "stored", "{v}");
    let m = CHUNK as u64;
    assert_eq!(fake.fs_gets("d/twenty.bin"), vec![0, m, 2 * m]);
}

#[tokio::test]
async fn not_configured_is_a_typed_409_and_the_runner_is_never_dialled() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("a.txt", b"hello".to_vec());
    let st = boot(&fake, false).await;
    let resp = keep(st.addr, r#"{"path":"a.txt"}"#).send().await.unwrap();
    let (status, urn) = problem(resp).await;
    assert_eq!(status, 409);
    assert_eq!(urn, "urn:kb:errors:terminal-files-not-configured");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn request_validation_is_a_400_and_never_dials_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true).await;
    for body in [
        "not json".to_string(),
        "{}".to_string(),
        r#"{"path":""}"#.to_string(),
        r#"{"path":"a","root":"etc"}"#.to_string(),
        r#"{"path":"a","index":2}"#.to_string(),
        r#"{"path":"a","index":"1"}"#.to_string(),
        r#"{"path":"a","extra":1}"#.to_string(),
        r#"{"path":"a\u0000b"}"#.to_string(),
    ] {
        let resp = keep(st.addr, &body).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{body}");
    }
    // Over the 4 KiB body limit is 413 (the extractor refusal).
    let big = format!(r#"{{"path":"a","pad":"{}"}}"#, "x".repeat(5000));
    let resp = keep(st.addr, &big).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 413);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn index_zero_stores_a_metadata_only_stub_and_index_one_inlines_escaped_scrubbed_text() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let text = b"<script>alert(\"x\")</script> & AKIAABCDEFGHIJKLMNOP\n".to_vec();
    for n in ["a.txt", "b.txt", "c.txt"] {
        fake.add_file(n, text.clone());
    }
    let st = boot(&fake, true).await;
    let read = |rel: &str| std::fs::read_to_string(st.files_root.join(rel)).unwrap();

    // Default (absent) and an explicit 0: no inlined content at all.
    let v = keep_ok(st.addr, r#"{"path":"a.txt"}"#).await;
    assert_eq!(v["kb"]["inlined"], false, "{v}");
    let stub = read(v["kb"]["stub_rel"].as_str().unwrap());
    assert!(!stub.contains("id=\"content\""), "{stub}");
    assert!(!stub.contains("script") && !stub.contains("AKIA"), "{stub}");
    let v0 = keep_ok(st.addr, r#"{"path":"a.txt","index":0}"#).await;
    assert_eq!(v0["kb"]["stub_rel"], v["kb"]["stub_rel"]);

    // index 1 (number) and true: escaped, scrubbed, no raw tag.
    for (n, flag) in [("b.txt", "1"), ("c.txt", "true")] {
        let v = keep_ok(st.addr, &format!(r#"{{"path":"{n}","index":{flag}}}"#)).await;
        assert_eq!(v["kb"]["inlined"], true, "{v}");
        let stub = read(v["kb"]["stub_rel"].as_str().unwrap());
        assert!(stub.contains("<pre id=\"content\">"), "{stub}");
        assert!(
            stub.contains("&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; &amp;"),
            "{stub}"
        );
        assert!(!stub.contains("<script"), "nothing raw: {stub}");
        assert!(!stub.contains("AKIAABCDEFGHIJKLMNOP"), "scrubbed: {stub}");
    }
}

#[tokio::test]
async fn keeping_the_same_file_twice_is_created_false_with_the_same_id() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("a.txt", filler(1000));
    let st = boot(&fake, true).await;
    let first = keep_ok(st.addr, r#"{"path":"a.txt"}"#).await;
    assert_eq!(first["kb"]["created"], true);
    let second = keep_ok(st.addr, r#"{"path":"a.txt"}"#).await;
    assert_eq!(second["kb"]["created"], false, "{second}");
    assert_eq!(second["kb"]["id"], first["kb"]["id"]);
    assert_eq!(second["sha256"], first["sha256"]);
}

#[tokio::test]
async fn runner_refusals_map_to_typed_problems() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    {
        let mut sc = fake.script.lock().unwrap();
        sc.errs.insert("link".into(), "not-a-file".into());
        sc.errs.insert("../x".into(), "outside-root".into());
    }
    fake.add_file("empty.txt", Vec::new());
    let st = boot(&fake, true).await;
    for (body, status, urn) in [
        (
            r#"{"path":"link"}"#,
            422,
            "urn:kb:errors:terminal-not-a-file",
        ),
        (
            r#"{"path":"../x"}"#,
            403,
            "urn:kb:errors:terminal-outside-root",
        ),
        (
            r#"{"path":"missing.txt"}"#,
            404,
            "urn:kb:errors:terminal-not-found",
        ),
        (r#"{"path":"empty.txt"}"#, 400, "urn:kb:errors:bad-request"),
    ] {
        let resp = keep(st.addr, body).send().await.unwrap();
        assert_eq!(problem(resp).await, (status, urn.to_string()), "{body}");
    }
    assert_spool_empty(&st.cache, "after refusals").await;

    // The runner is down: 503, typed.
    let down = boot_with(&tmp.path().join("no-such.sock"), true, |_, _| {}).await;
    let resp = keep(down.addr, r#"{"path":"a.txt"}"#).send().await.unwrap();
    assert_eq!(
        problem(resp).await,
        (503, "urn:kb:errors:terminal-runner-unavailable".to_string())
    );
}

#[tokio::test]
async fn a_file_that_changes_mid_read_is_409_and_a_runner_error_is_502_with_no_spool_left() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("moving.bin", filler(20 * MIB));
    fake.edit("moving.bin", |f| {
        f.mtime_changes_from_offset = Some(CHUNK as u64)
    });
    fake.add_file("grown.bin", filler(20 * MIB));
    fake.edit("grown.bin", |f| {
        f.size_changes_from_offset = Some(CHUNK as u64)
    });
    fake.add_file("broken.bin", filler(20 * MIB));
    fake.edit("broken.bin", |f| f.fail_from_offset = Some(CHUNK as u64));
    let st = boot(&fake, true).await;

    let resp = keep(st.addr, r#"{"path":"moving.bin"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(
        problem(resp).await,
        (409, "urn:kb:errors:terminal-file-changed".to_string())
    );
    assert_eq!(fake.fs_gets("moving.bin"), vec![0, CHUNK as u64]);
    assert_spool_empty(&st.cache, "after a mid-stream change").await;

    let resp = keep(st.addr, r#"{"path":"grown.bin"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(
        problem(resp).await,
        (409, "urn:kb:errors:terminal-file-changed".to_string())
    );
    assert_spool_empty(&st.cache, "after a mid-stream size change").await;

    let resp = keep(st.addr, r#"{"path":"broken.bin"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 502);
    assert_spool_empty(&st.cache, "after a mid-stream runner error").await;
}

#[tokio::test]
async fn a_dropped_request_mid_stream_leaves_no_spool() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("stall.bin", filler(20 * MIB));
    fake.edit("stall.bin", |f| f.stall_from_offset = Some(CHUNK as u64));
    let st = boot(&fake, true).await;
    let addr = st.addr;
    let handle = tokio::spawn(async move {
        let _ = keep(addr, r#"{"path":"stall.bin"}"#).send().await;
    });
    for _ in 0..100 {
        if fake.fs_gets("stall.bin").contains(&(CHUNK as u64)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        fake.fs_gets("stall.bin").contains(&(CHUNK as u64)),
        "the keep reached its second chunk"
    );
    assert!(
        !spool_leftovers(&st.cache).is_empty(),
        "a spool exists while the stream is in flight"
    );
    handle.abort();
    assert_spool_empty(&st.cache, "after the client went away").await;
}

// --------------------------------------------------------------- blob read

#[tokio::test]
async fn a_kept_original_is_always_an_octet_stream_attachment() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let page = b"<html><script>document.title='x'</script></html>".to_vec();
    fake.add_file("x.html", page.clone());
    let sniffed = filler(3000);
    fake.add_named("weird", "../a\"b\u{202E}.html", sniffed.clone());
    let st = boot(&fake, true).await;

    let v = keep_ok(st.addr, r#"{"path":"x.html"}"#).await;
    let id = v["kb"]["id"].as_str().unwrap().to_string();
    let resp = kept_ready(st.addr, &id).await;
    assert_eq!(hdr(&resp, "content-type"), "application/octet-stream");
    assert_eq!(
        hdr(&resp, "content-disposition"),
        "attachment; filename=\"x.html\"; filename*=UTF-8''x.html"
    );
    assert_eq!(hdr(&resp, "x-content-type-options"), "nosniff");
    assert_eq!(hdr(&resp, "cache-control"), "no-store");
    assert_eq!(hdr(&resp, "content-length"), page.len().to_string());
    assert_eq!(resp.bytes().await.unwrap().to_vec(), page);

    // An extra query (a caller path) is never read.
    let resp = kept_get(st.addr, &id)
        .query(&[("path", "/etc/passwd"), ("root", "up")])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(resp.bytes().await.unwrap().to_vec(), page);

    // A hostile stored name is sanitised in the disposition.
    let v = keep_ok(st.addr, r#"{"path":"weird"}"#).await;
    let id = v["kb"]["id"].as_str().unwrap().to_string();
    let resp = kept_ready(st.addr, &id).await;
    assert_eq!(
        hdr(&resp, "content-disposition"),
        "attachment; filename=\"ab.html\"; filename*=UTF-8''ab.html"
    );
    assert_eq!(hdr(&resp, "content-type"), "application/octet-stream");
    assert_eq!(
        resp.bytes().await.unwrap().to_vec(),
        sniffed,
        "byte-identical"
    );
}

const NOT_A_STUB: &str =
    "<!doctype html><html><head><title>plain</title></head><body><h1>plain</h1></body></html>";
// Claims to be an upload stub but has no sibling blob.
const BLOBLESS_STUB: &str = "<!doctype html><html><head><title>b</title><meta name=\"kb-category\" content=\"upload\"><meta name=\"kb-upload-sha256\" content=\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"><meta name=\"kb-upload-name\" content=\"b.bin\"></head><body><h1>b</h1></body></html>";

#[tokio::test]
async fn every_non_stub_case_is_the_same_404_with_no_existence_oracle() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("a.txt", b"original bytes".to_vec());
    fake.add_file("b.txt", b"second original".to_vec());
    let st = boot_with(&fake.socket, true, |files, smoke| {
        std::fs::write(files.join("plain.html"), NOT_A_STUB).unwrap();
        std::fs::write(files.join("blobless.html"), BLOBLESS_STUB).unwrap();
        std::fs::write(smoke.join("only-smoke.html"), NOT_A_STUB).unwrap();
    })
    .await;

    // A real kept file, to tamper with and to delete.
    let a = keep_ok(st.addr, r#"{"path":"a.txt"}"#).await;
    let a_id = a["kb"]["id"].as_str().unwrap().to_string();
    let a_blob = {
        let resp = kept_ready(st.addr, &a_id).await;
        assert_eq!(resp.bytes().await.unwrap().as_ref(), b"original bytes");
        find_blob(&st.files_root, a["sha256"].as_str().unwrap())
    };
    let b = keep_ok(st.addr, r#"{"path":"b.txt"}"#).await;
    let b_id = b["kb"]["id"].as_str().unwrap().to_string();
    kept_ready(st.addr, &b_id).await;
    let b_blob = find_blob(&st.files_root, b["sha256"].as_str().unwrap());
    assert_ne!(a_blob, b_blob, "two distinct blobs");

    let plain_id = doc_id(st.addr, "files", "plain.html").await;
    let blobless_id = doc_id(st.addr, "files", "blobless.html").await;
    let seed_id = doc_id(st.addr, "files", "seed.md").await;
    let smoke_id = doc_id(st.addr, "smoke", "only-smoke.html").await;

    // Tamper `a` (sha mismatch) and delete `b` (blob missing).
    std::fs::write(&a_blob, b"tampered bytes").unwrap();
    std::fs::remove_file(&b_blob).unwrap();

    let mut bodies: Vec<(String, String)> = Vec::new();
    for (what, id) in [
        ("unknown id", "0123456789abcdef".to_string()),
        ("invalid id chars", "not.an.id".to_string()),
        ("non-stub doc", plain_id),
        ("markdown doc", seed_id),
        ("stub without a blob", blobless_id),
        ("id of a doc in another kb", smoke_id),
        ("sha mismatch", a_id),
        ("deleted blob", b_id),
    ] {
        let resp = kept_get(st.addr, &id).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 404, "{what}");
        assert_eq!(
            hdr(&resp, "content-type"),
            "application/problem+json",
            "{what}"
        );
        assert_eq!(hdr(&resp, "cache-control"), "no-store", "{what}");
        bodies.push((what.to_string(), resp.text().await.unwrap()));
    }
    // With no files corpus configured the answer is the same again.
    let unconfigured = boot(&fake, false).await;
    let resp = kept_get(unconfigured.addr, "0123456789abcdef")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    bodies.push(("not configured".to_string(), resp.text().await.unwrap()));

    let (first_what, first) = &bodies[0];
    for (what, body) in &bodies {
        assert_eq!(body, first, "`{what}` differs from `{first_what}`");
    }
    assert!(!first.contains("tampered") && !first.contains("original"));
}

#[tokio::test]
async fn keeping_with_index_after_a_metadata_only_keep_upgrades_the_stub_truthfully() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("a.txt", b"findable-needle text\n".to_vec());
    let st = boot(&fake, true).await;
    let read = |rel: &str| std::fs::read_to_string(st.files_root.join(rel)).unwrap();

    let v0 = keep_ok(st.addr, r#"{"path":"a.txt"}"#).await;
    assert_eq!(v0["kb"]["inlined"], false, "{v0}");
    assert!(!read(v0["kb"]["stub_rel"].as_str().unwrap()).contains("findable-needle"));

    let v1 = keep_ok(st.addr, r#"{"path":"a.txt","index":1}"#).await;
    assert_eq!(v1["kb"]["id"], v0["kb"]["id"]);
    assert_eq!(v1["kb"]["inlined"], true, "{v1}");
    assert!(read(v1["kb"]["stub_rel"].as_str().unwrap()).contains("findable-needle"));

    // index 0 over an inlined stub leaves the text and reports it.
    let v2 = keep_ok(st.addr, r#"{"path":"a.txt","index":0}"#).await;
    assert_eq!(v2["kb"]["inlined"], true, "{v2}");
    assert!(read(v2["kb"]["stub_rel"].as_str().unwrap()).contains("findable-needle"));
}

#[tokio::test]
async fn the_first_use_sweeps_an_aged_spool_and_spares_a_fresh_one() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("a.txt", filler(100));
    let st = boot(&fake, true).await;
    let dir = st.cache.join("term-upload-spool");
    std::fs::create_dir_all(&dir).unwrap();
    let old = dir.join("999-1-0.spool");
    let fresh = dir.join("999-2-0.spool");
    std::fs::write(&old, b"x").unwrap();
    std::fs::write(&fresh, b"y").unwrap();
    let aged = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(aged)
        .unwrap();
    keep_ok(st.addr, r#"{"path":"a.txt"}"#).await;
    assert!(!old.exists(), "aged spool must be swept on first use");
    assert!(fresh.exists(), "a fresh spool belongs to a live request");
}

// ------------------------------------------------------- kept list (FXKEPT)

/// Write a hand-made file stub (the filestore's own layout) at `rel` under
/// the files corpus with a fixed mtime, plus its `<stem>.txt.kbblob` sibling.
#[allow(clippy::too_many_arguments)]
fn write_stub(
    root: &std::path::Path,
    rel: &str,
    category: &str,
    name: &str,
    size: &str,
    term: &str,
    inline: bool,
    mtime: i64,
) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let sha = format!("{:0>64}", format!("{:x}", mtime.unsigned_abs()));
    let content = if inline {
        "<pre id=\"content\">hello</pre>\n"
    } else {
        ""
    };
    let html = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\n<title>{name}</title>\n\
<meta name=\"kb-category\" content=\"{category}\">\n\
<meta name=\"kb-upload-sha256\" content=\"{sha}\">\n\
<meta name=\"kb-upload-mime\" content=\"text/plain\">\n\
<meta name=\"kb-upload-size\" content=\"{size}\">\n\
<meta name=\"kb-upload-term\" content=\"{term}\">\n\
<meta name=\"kb-upload-name\" content=\"{name}\">\n\
</head><body>\n<h1 id=\"upload\">{name}</h1>\n{content}</body></html>\n"
    );
    std::fs::write(&path, html).unwrap();
    // The stub's one sibling original (the list skips a stub without it).
    std::fs::write(path.with_extension("txt.kbblob"), b"x").unwrap();
    let f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(mtime.unsigned_abs()))
        .unwrap();
}

fn list_req(addr: std::net::SocketAddr, query: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .get(format!("http://{addr}/api/terms/files/kept{query}"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
}

/// The list once it holds `want` rows (the watcher indexes asynchronously).
async fn list_ready(addr: std::net::SocketAddr, want: usize) -> serde_json::Value {
    common::poll_until("the kept list indexed", || async move {
        let resp = list_req(addr, "?limit=200").send().await.ok()?;
        if resp.status().as_u16() != 200 {
            return None;
        }
        let v: serde_json::Value = resp.json().await.ok()?;
        (v["items"].as_array()?.len() == want).then_some(v)
    })
    .await
}

#[tokio::test]
async fn the_kept_list_is_newest_first_with_stub_fields_and_skips_non_stubs() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot_with(&fake.socket, true, |root, _| {
        write_stub(
            root,
            "u/old.html",
            "upload",
            "old.txt",
            "10",
            "abcd1234",
            false,
            1_700_000_100,
        );
        write_stub(
            root,
            "u/new.html",
            "upload",
            "new <b>.txt",
            "2048",
            "abcd1234",
            true,
            1_700_000_300,
        );
        // Equal mtimes: the tie breaks on the id, ascending.
        write_stub(
            root,
            "u/tie-a.html",
            "upload",
            "tie-a.txt",
            "1",
            "abcd1234",
            false,
            1_700_000_200,
        );
        write_stub(
            root,
            "u/tie-b.html",
            "upload",
            "tie-b.txt",
            "1",
            "abcd1234",
            false,
            1_700_000_200,
        );
        // Skipped: another category, a bad terminal id keeps the row (term null),
        // a forged stub (non-numeric size), a stub without a name.
        write_stub(
            root,
            "u/other.html",
            "note",
            "other.txt",
            "1",
            "abcd1234",
            false,
            1_700_000_400,
        );
        write_stub(
            root,
            "u/forged.html",
            "upload",
            "forged.txt",
            "NaN",
            "abcd1234",
            false,
            1_700_000_500,
        );
        write_stub(
            root,
            "u/badterm.html",
            "upload",
            "badterm.txt",
            "5",
            "BAD ID!",
            false,
            1_700_000_050,
        );
        write_stub(
            root,
            "u/noname.html",
            "upload",
            "",
            "5",
            "abcd1234",
            false,
            1_700_000_600,
        );
    })
    .await;
    let v = list_ready(st.addr, 5).await;
    assert_eq!(v["kb"], "files");
    assert!(v["next_cursor"].is_null());
    let items = v["items"].as_array().unwrap();
    let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
    assert_eq!(names[0], "new <b>.txt", "{names:?}");
    assert_eq!(names[3], "old.txt", "{names:?}");
    assert_eq!(names[4], "badterm.txt", "{names:?}");
    // Equal mtimes: id ascending.
    assert_eq!(items[1]["kept_at"], 1_700_000_200);
    assert_eq!(items[2]["kept_at"], 1_700_000_200);
    assert!(
        items[1]["id"].as_str() < items[2]["id"].as_str(),
        "{items:?}"
    );
    // Fields.
    let new = &items[0];
    assert_eq!(new["size"], 2048);
    assert_eq!(new["kept_at"], 1_700_000_300);
    assert_eq!(new["term_id"], "abcd1234");
    assert_eq!(new["mime"], "text/plain");
    assert_eq!(new["indexed"], true);
    assert_eq!(new["stub_rel"], "u/new.html");
    assert_eq!(new["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(items[3]["indexed"], false);
    assert!(items[4]["term_id"].is_null(), "a bad term id is not echoed");
    // The list never dials the runner.
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn kept_list_pages_by_cursor_and_walks_every_row_exactly_once() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot_with(&fake.socket, true, |root, _| {
        for i in 0..52i64 {
            // Pairs share an mtime so the cursor must carry the tie-break.
            let mtime = 1_700_000_000 + i / 2;
            write_stub(
                root,
                &format!("u/f{i:02}.html"),
                "upload",
                &format!("f{i:02}.txt"),
                "1",
                "abcd1234",
                false,
                mtime,
            );
        }
    })
    .await;
    let all = list_ready(st.addr, 52).await;
    let all_ids: Vec<String> = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect();

    // Default page is 50, then the rest.
    let first: serde_json::Value = list_req(st.addr, "")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 50);
    let cur = first["next_cursor"].as_str().unwrap().to_string();
    let second: serde_json::Value = list_req(st.addr, &format!("?cursor={cur}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(second["items"].as_array().unwrap().len(), 2);
    assert!(second["next_cursor"].is_null());

    // A walk with limit 7 returns every row exactly once, in order.
    let mut seen: Vec<String> = Vec::new();
    let mut query = "?limit=7".to_string();
    loop {
        let page: serde_json::Value = list_req(st.addr, &query)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        for i in page["items"].as_array().unwrap() {
            seen.push(i["id"].as_str().unwrap().to_string());
        }
        match page["next_cursor"].as_str() {
            Some(c) => query = format!("?limit=7&cursor={c}"),
            None => break,
        }
    }
    assert_eq!(seen, all_ids);
}

#[tokio::test]
async fn kept_list_validates_limit_and_cursor_and_200_is_the_ceiling() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true).await;
    for q in [
        "?limit=201",
        "?limit=0",
        "?limit=abc",
        "?limit=-1",
        "?cursor=zz",
        "?cursor=",
        "?cursor=6e6f2d636f6c6f6e",
    ] {
        let resp = list_req(st.addr, q).send().await.unwrap();
        let (status, urn) = problem(resp).await;
        assert_eq!(status, 400, "{q}");
        assert_eq!(urn, "urn:kb:errors:bad-request", "{q}");
    }
    let resp = list_req(st.addr, "?limit=200").send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(hdr(&resp, "cache-control"), "no-store");
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["items"].as_array().unwrap().len(), 0);
    assert!(v["next_cursor"].is_null());
}

#[tokio::test]
async fn kept_list_without_a_files_corpus_is_the_keep_routes_typed_409() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, false).await;
    let resp = list_req(st.addr, "").send().await.unwrap();
    let (status, urn) = problem(resp).await;
    assert_eq!(status, 409);
    assert_eq!(urn, "urn:kb:errors:terminal-files-not-configured");
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_static_kept_route_is_never_captured_by_an_id_route() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(&fake, true).await;
    // `files` is a valid terminal id: the static list route wins its own
    // path and answers without dialling the runner ...
    let resp = list_req(st.addr, "").send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert!(v["items"].is_array());
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
    // ... while `/terms/files/read` still reaches the `{id}` route (it dials
    // the runner and never answers with the list shape).
    let resp = reqwest::Client::new()
        .get(format!("http://{}/api/terms/files/read", st.addr))
        .header("Origin", format!("http://{}", st.addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    let text = resp.text().await.unwrap_or_default();
    assert!(!text.contains("\"items\""), "{text}");
    assert!(
        fake.conns.load(Ordering::SeqCst) >= 1,
        "the id route must dial the runner"
    );
}

/// Poll until the list reports `want_items` on a `limit=200` page.
async fn list_page_ready(addr: std::net::SocketAddr, want_items: usize) -> serde_json::Value {
    common::poll_until("the kept list indexed", || async move {
        let resp = list_req(addr, "?limit=200").send().await.ok()?;
        if resp.status().as_u16() != 200 {
            return None;
        }
        let v: serde_json::Value = resp.json().await.ok()?;
        (v["items"].as_array()?.len() == want_items).then_some(v)
    })
    .await
}

#[tokio::test]
async fn a_stub_whose_blob_is_gone_or_ambiguous_is_skipped_and_the_page_still_fills() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot_with(&fake.socket, true, |root, _| {
        for i in 0..6i64 {
            write_stub(
                root,
                &format!("u/s{i}.html"),
                "upload",
                &format!("s{i}.txt"),
                "1",
                "abcd1234",
                false,
                1_700_000_000 + i,
            );
        }
        // Newest two are ghosts: s5 lost its blob, s4 has two blobs and
        // neither has the ending of its name.
        std::fs::remove_file(root.join("u/s5.txt.kbblob")).unwrap();
        std::fs::write(root.join("u/s4.pdf.kbblob"), b"y").unwrap();
        std::fs::rename(root.join("u/s4.txt.kbblob"), root.join("u/s4.md.kbblob")).unwrap();
        // s3: the blob name is not a regular file (a directory).
        std::fs::remove_file(root.join("u/s3.txt.kbblob")).unwrap();
        std::fs::create_dir(root.join("u/s3.txt.kbblob")).unwrap();
    })
    .await;
    let v = list_page_ready(st.addr, 3).await;
    let names: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["s2.txt", "s1.txt", "s0.txt"]);
    assert!(v.get("truncated").is_none(), "{v}");
    // The page is filled from later rows: limit 2 over 3 survivors.
    let page: serde_json::Value = list_req(st.addr, "?limit=2")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let got: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(got, ["s2.txt", "s1.txt"]);
    assert!(page["next_cursor"].is_string());
}

/// The files of one terminal: an ended one has no runner to ask, and its files
/// may lie behind a thousand newer ones.
#[tokio::test]
async fn the_kept_list_of_one_terminal_finds_its_files_behind_a_thousand_others() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let others = kb_server::terminal::files_read::KEPT_ROWS_CAP + 1;
    let st = boot_with(&fake.socket, true, |root, _| {
        let put = |dir: &str, name: &str, term: &str, at: i64| {
            write_stub(
                root,
                &format!("2026/01/{dir}/{name}.html"),
                "upload",
                &format!("{name}.txt"),
                "1",
                term,
                false,
                at,
            );
        };
        put("mine0001", "first", "mine0001", 1_700_000_001);
        put("mine0001", "second", "mine0001", 1_700_000_002);
        // In that folder, but the stub names another terminal.
        put("mine0001", "stray", "other001", 1_700_000_003);
        for i in 0..others as i64 {
            put(
                "other001",
                &format!("c{i:04}"),
                "other001",
                1_700_001_000 + i,
            );
        }
    })
    .await;
    wait_files_indexed(st.addr, others + 4).await;
    let get = |query: &'static str| async move {
        let resp = list_req(st.addr, query).send().await.unwrap();
        let status = resp.status().as_u16();
        (status, resp.json::<serde_json::Value>().await.unwrap())
    };
    let names = |page: &serde_json::Value| -> Vec<String> {
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["name"].as_str().unwrap().to_string())
            .collect()
    };
    let (_, all) = get("?limit=200").await;
    assert!(!names(&all).iter().any(|n| n == "first.txt"));
    let (status, mine) = get("?term=mine0001").await;
    assert_eq!(status, 200);
    assert_eq!(names(&mine), ["second.txt", "first.txt"]);
    assert!(mine["truncated"].is_null());
    assert!(mine["next_cursor"].is_null());
    // The limit and the cursor count that terminal's files only.
    let (_, page) = get("?term=mine0001&limit=1").await;
    assert_eq!(names(&page), ["second.txt"]);
    let cursor = page["next_cursor"].as_str().unwrap();
    let rest: serde_json::Value =
        list_req(st.addr, &format!("?term=mine0001&limit=1&cursor={cursor}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    assert_eq!(names(&rest), ["first.txt"]);
    assert!(rest["next_cursor"].is_null());
    // One nobody knows has none; a name that is no terminal's is refused.
    let (status, none) = get("?term=nobody01").await;
    assert_eq!((status, names(&none).len()), (200, 0));
    let (status, _) = get("?term=..%2Fmine0001").await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn more_kept_rows_than_the_cap_are_cut_oldest_first_and_flagged_truncated() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let total = kb_server::terminal::files_read::KEPT_ROWS_CAP + 3;
    let st = boot_with(&fake.socket, true, |root, _| {
        for i in 0..total as i64 {
            write_stub(
                root,
                &format!("u/c{i:04}.html"),
                "upload",
                &format!("c{i:04}.txt"),
                "1",
                "abcd1234",
                false,
                1_700_000_000 + i,
            );
        }
    })
    .await;
    // The watcher indexes asynchronously: the cap shows before the last stub is
    // in, and a row that arrives between two pages moves the cut.
    let addr = st.addr;
    wait_files_indexed(addr, total + 1).await;
    let first: serde_json::Value = common::poll_until("the cap reached", || async move {
        let v: serde_json::Value = list_req(addr, "?limit=200")
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        (v["truncated"] == true).then_some(v)
    })
    .await;
    // Walk every page: exactly the cap, newest kept, oldest dropped.
    let mut names: Vec<String> = Vec::new();
    let mut page = first;
    loop {
        assert_eq!(page["truncated"], true, "truncated rides every page");
        for i in page["items"].as_array().unwrap() {
            names.push(i["name"].as_str().unwrap().to_string());
        }
        let Some(c) = page["next_cursor"].as_str() else {
            break;
        };
        page = list_req(st.addr, &format!("?limit=200&cursor={c}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(names.len(), kb_server::terminal::files_read::KEPT_ROWS_CAP);
    assert_eq!(names[0], format!("c{:04}.txt", total - 1));
    assert_eq!(names.last().unwrap(), "c0003.txt");
    assert!(!names.iter().any(|n| n == "c0000.txt"), "oldest dropped");
    // A cursor into the cut-off region is an empty page that still says so.
    let cut = hex_cursor(1, "aaaa");
    let page: serde_json::Value = list_req(st.addr, &format!("?cursor={cut}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 0);
    assert!(page["next_cursor"].is_null());
    assert_eq!(page["truncated"], true);
}

// KEPTPERF: stubs share mtimes across the cap boundary (groups of four, the
// cut falls inside the oldest group). The bounded selection must keep exactly
// the cap, in (mtime desc, id asc) order, with no row lost or repeated across
// cursor pages, and drop only the tied rows with the largest ids.
#[tokio::test]
async fn ties_in_mtime_across_the_cap_boundary_keep_the_old_order_and_the_exact_cut() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let cap = kb_server::terminal::files_read::KEPT_ROWS_CAP;
    let total = cap + 2;
    let st = boot_with(&fake.socket, true, |root, _| {
        for i in 0..total as i64 {
            write_stub(
                root,
                &format!("u/t{i:04}.html"),
                "upload",
                &format!("t{i:04}.txt"),
                "1",
                "abcd1234",
                false,
                1_700_000_000 + i / 4,
            );
        }
    })
    .await;
    let addr = st.addr;
    wait_files_indexed(addr, total + 1).await;
    let first: serde_json::Value = common::poll_until("the cap reached", || async move {
        let v: serde_json::Value = list_req(addr, "?limit=200")
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        (v["truncated"] == true).then_some(v)
    })
    .await;
    let mut rows: Vec<(i64, String, String)> = Vec::new();
    let mut page = first;
    loop {
        assert_eq!(page["truncated"], true, "truncated rides every page");
        for i in page["items"].as_array().unwrap() {
            rows.push((
                i["kept_at"].as_i64().unwrap(),
                i["id"].as_str().unwrap().to_string(),
                i["name"].as_str().unwrap().to_string(),
            ));
        }
        let Some(c) = page["next_cursor"].as_str() else {
            break;
        };
        page = list_req(st.addr, &format!("?limit=200&cursor={c}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(rows.len(), cap, "exactly the cap, none lost or repeated");
    let mut want = rows.clone();
    want.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    assert_eq!(rows, want, "mtime desc, id asc across every page");
    let mut ids: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), cap, "no repeated row across pages");
    // The oldest tie group (t0000..t0003) lost exactly its two largest ids.
    let oldest: Vec<&(i64, String, String)> =
        rows.iter().filter(|r| r.0 == 1_700_000_000).collect();
    assert_eq!(oldest.len(), 2, "the cut falls inside the oldest tie group");
    assert!(
        oldest
            .iter()
            .all(|r| ["t0000.txt", "t0001.txt", "t0002.txt", "t0003.txt"].contains(&r.2.as_str())),
        "only the oldest group is cut"
    );
}

/// Waits until the files corpus holds `want` documents (its seed included).
async fn wait_files_indexed(addr: std::net::SocketAddr, want: usize) {
    common::poll_until("every stub indexed", || async move {
        let kbs: serde_json::Value = reqwest::Client::new()
            .get(format!("http://{addr}/api/kbs"))
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let files = kbs.as_array()?.iter().find(|k| k["name"] == "files")?;
        (files["doc_count"].as_u64()? >= want as u64).then_some(())
    })
    .await;
}

fn hex_cursor(mtime: i64, id: &str) -> String {
    format!("{mtime}:{id}")
        .bytes()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[tokio::test]
async fn the_kept_list_reads_only_upload_rows_among_mixed_categories() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot_with(&fake.socket, true, |root, _| {
        for i in 0..6i64 {
            write_stub(
                root,
                &format!("u/up{i}.html"),
                "upload",
                &format!("up{i}.txt"),
                "1",
                "abcd1234",
                false,
                1_700_000_000 + i,
            );
        }
        // Newer than every upload, so a leak of any category would show first.
        for (i, cat) in ["note", "memory", "plan", "upload-x", "Upload"]
            .iter()
            .enumerate()
        {
            write_stub(
                root,
                &format!("o/o{i}.html"),
                cat,
                &format!("o{i}.txt"),
                "1",
                "abcd1234",
                false,
                1_700_001_000 + i as i64,
            );
        }
    })
    .await;
    let v = list_ready(st.addr, 6).await;
    let names: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["up5.txt", "up4.txt", "up3.txt", "up2.txt", "up1.txt", "up0.txt"]
    );
    assert!(
        v.get("truncated").is_none(),
        "truncated is on the wire only when true"
    );
    assert!(v["next_cursor"].is_null());
    // Paging is unchanged: a page of two hands back a cursor to the rest.
    let p1: serde_json::Value = list_req(st.addr, "?limit=2")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(p1["items"].as_array().unwrap().len(), 2);
    let c = p1["next_cursor"].as_str().unwrap();
    let p2: serde_json::Value = list_req(st.addr, &format!("?limit=200&cursor={c}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(p2["items"].as_array().unwrap().len(), 4);
}

// ------------------------------------------------- the session of a kept file

/// One `start` beat of `SID`. With `claim` it names the terminal and carries
/// the pane's pid (a verified binding); without, only the folder matches.
async fn beat(addr: std::net::SocketAddr, harness: &str, claim: bool) {
    // The daemon learns the pane's pid from the runner's `list`.
    let listed = reqwest::Client::new()
        .get(format!("http://{addr}/api/terms"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(listed.status().as_u16(), 200);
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

#[tokio::test]
async fn keep_in_kb_records_the_verified_session_and_never_a_guess() {
    for (harness, claim) in [("claude", true), ("omp", true), ("claude", false)] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path());
        fake.script.lock().unwrap().list_harness = Some(harness.to_string());
        fake.add_file("note.txt", b"a kept note".to_vec());
        let st = boot(&fake, true).await;
        beat(st.addr, harness, claim).await;
        keep_ok(st.addr, r#"{"path":"note.txt"}"#).await;
        let v = list_ready(st.addr, 1).await;
        let row = &v["items"][0];
        if claim {
            assert_eq!(row["session_id"], SID, "{harness}: {row}");
        } else {
            assert!(row.get("session_id").is_none(), "{row}");
        }
    }
}

#[tokio::test]
async fn keep_in_kb_with_no_session_records_none() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.add_file("note.txt", b"a kept note".to_vec());
    let st = boot(&fake, true).await;
    keep_ok(st.addr, r#"{"path":"note.txt"}"#).await;
    let v = list_ready(st.addr, 1).await;
    assert!(v["items"][0].get("session_id").is_none(), "{v}");
}

#[tokio::test]
async fn a_damaged_session_value_is_left_out_and_the_row_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot_with(&fake.socket, true, |root, _| {
        for (file, value, mtime) in [
            ("good", "s-1", 1_700_000_300),
            ("damaged", "not a session", 1_700_000_200),
            ("without", "", 1_700_000_100),
        ] {
            let rel = format!("u/{file}.html");
            write_stub(
                root,
                &rel,
                "upload",
                &format!("{file}.txt"),
                "1",
                TERM_ID,
                false,
                mtime,
            );
            if value.is_empty() {
                continue;
            }
            let path = root.join(rel);
            let page = std::fs::read_to_string(&path).unwrap().replace(
                "</head>",
                &format!("<meta name=\"kb-upload-session\" content=\"{value}\">\n</head>"),
            );
            std::fs::write(&path, page).unwrap();
            let f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            f.set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(mtime.unsigned_abs()),
            )
            .unwrap();
        }
    })
    .await;
    let v = list_ready(st.addr, 3).await;
    let items = v["items"].as_array().unwrap();
    assert_eq!(items[0]["session_id"], "s-1", "{v}");
    assert_eq!(items[1]["name"], "damaged.txt");
    assert!(items[1].get("session_id").is_none(), "{v}");
    assert!(items[2].get("session_id").is_none(), "{v}");
}

#[tokio::test]
async fn the_same_bytes_under_another_ending_stay_one_listed_and_downloadable_file() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let bytes = b"the same text twice\n".to_vec();
    fake.add_file("report.txt", bytes.clone());
    fake.add_file("report.md", bytes.clone());
    let st = boot(&fake, true).await;
    let first = keep_ok(st.addr, r#"{"path":"report.txt"}"#).await;
    let second = keep_ok(st.addr, r#"{"path":"report.md"}"#).await;
    let id = first["kb"]["id"].as_str().unwrap().to_string();
    assert_eq!(second["kb"]["id"], id.as_str(), "one page");
    let v = list_ready(st.addr, 1).await;
    assert_eq!(v["items"][0]["name"], "report.md", "the later name");
    assert_eq!(v["items"][0]["sha256"], sha_hex(&bytes));
    let resp = kept_ready(st.addr, &id).await;
    assert!(hdr(&resp, "content-disposition").contains("report.md"));
    assert_eq!(resp.bytes().await.unwrap().to_vec(), bytes);
}
