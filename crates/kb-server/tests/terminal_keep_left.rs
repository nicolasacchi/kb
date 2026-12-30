//! The documents a session left in its folder (KEEPPLANS), over the REAL router
//! with a FAKE scripted unix runner that speaks `fs_doc`: the list on the card,
//! and `POST /api/terms/files/keep`.
//!
//! The session has ended and has no terminal; its folder does not exist here,
//! so whatever the daemon says of a file it says from the capture. The gate rows
//! live in `terms_gate.rs`. Every payload is synthetic.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalFilesSection, TerminalSection,
    UiSection,
};
use kb_core::ids::ArtifactId;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const CWD: &str = "/work/keepleft-demo";
const SID: &str = "0a1b2c3d-1111-4000-8000-000000000000";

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

/// What the fake runner answers for a path: bytes, or an error line.
#[derive(Clone)]
enum Answer {
    Doc(String),
    Refused(&'static str, &'static str),
}

struct Fake {
    asked: Arc<Mutex<Vec<Value>>>,
    answers: Arc<Mutex<HashMap<String, Answer>>>,
    socket: PathBuf,
}

impl Fake {
    fn set(&self, path: &str, answer: Answer) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert(path.to_string(), answer);
    }

    fn asked(&self) -> Vec<Value> {
        let asked = self.asked.lock().unwrap();
        asked
            .iter()
            .filter(|r| r["op"] == "fs_doc")
            .cloned()
            .collect()
    }
}

fn spawn_fake(dir: &Path) -> Fake {
    let socket = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let asked: Arc<Mutex<Vec<Value>>> = Arc::default();
    let answers: Arc<Mutex<HashMap<String, Answer>>> = Arc::default();
    let (seen, script) = (asked.clone(), answers.clone());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let mut reader = tokio::io::BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).await.is_err() {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap_or_default();
            let path = req["path"].as_str().unwrap_or_default().to_string();
            seen.lock().unwrap().push(req);
            let answer = script.lock().unwrap().get(&path).cloned();
            let (head, body) = match answer {
                Some(Answer::Doc(text)) => {
                    let name = path.rsplit('/').next().unwrap();
                    let len = text.len();
                    let data = json!({"size": len, "len": len, "mtime_unix": 1, "name": name});
                    (json!({"status": "ok", "data": data}), text)
                }
                Some(Answer::Refused(code, message)) => (
                    json!({"status": "err", "code": code, "message": message}),
                    String::new(),
                ),
                None => (
                    json!({"status": "err", "code": "not-found", "message": "no such file"}),
                    String::new(),
                ),
            };
            let mut stream = reader.into_inner();
            let _ = stream.write_all(format!("{head}\n{body}").as_bytes()).await;
        }
    });
    Fake {
        asked,
        answers,
        socket,
    }
}

/// A Claude Code session that made two documents, changed one that was there,
/// edited another and made a source file.
fn transcript() -> String {
    let time = |n: usize| format!("2026-12-01T10:{n:02}:00Z");
    let mut lines = vec![json!({
        "type": "user", "sessionId": SID, "cwd": CWD, "timestamp": time(0),
        "promptSource": "typed", "message": {"role": "user", "content": "Write the plan"},
    })];
    let calls = [
        ("Write", "docs/plan.md", json!({"type": "create"})),
        ("Write", "README.md", json!({"type": "update"})),
        ("Edit", "docs/guide.md", Value::Null),
        ("Write", "report.html", json!({"type": "create"})),
        ("Write", "src/main.rs", json!({"type": "create"})),
    ];
    for (i, (tool, path, result)) in calls.into_iter().enumerate() {
        let id = format!("call-{i}");
        lines.push(json!({
            "type": "assistant", "sessionId": SID, "cwd": CWD, "timestamp": time(2 * i + 1),
            "message": {"role": "assistant", "model": "model-x", "content": [
                {"type": "tool_use", "id": id, "name": tool,
                 "input": {"file_path": format!("{CWD}/{path}")}}]},
        }));
        let mut answer = json!({
            "type": "user", "sessionId": SID, "cwd": CWD, "timestamp": time(2 * i + 2),
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": id, "content": "ok"}]},
        });
        if !result.is_null() {
            answer["toolUseResult"] = result;
        }
        lines.push(answer);
    }
    let lines: Vec<String> = lines.iter().map(Value::to_string).collect();
    lines.join("\n")
}

struct Stack {
    _tmp: tempfile::TempDir,
    addr: SocketAddr,
    files: PathBuf,
}

/// The daemon over a sessions corpus with the one capture and a files corpus.
/// `socket` switches the terminal tier on, `files` names the files corpus.
async fn boot(socket: Option<&Path>, files: bool) -> Stack {
    let capture = common::wrap_transcript(SID, &transcript());
    boot_with(&capture, socket, files).await
}

async fn boot_with(capture: &str, socket: Option<&Path>, files: bool) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let (sessions, files_root) = (tmp.path().join("sessions"), tmp.path().join("files"));
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::create_dir_all(&files_root).unwrap();
    std::fs::write(
        sessions.join(format!("session-20261201T100000Z-{SID}.html")),
        capture,
    )
    .unwrap();
    std::fs::write(files_root.join("seed.md"), "# Seed\n\nx\n").unwrap();
    let daemon = format!(
        "keepleft-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let kb = BTreeMap::from([
        (KbName::new("sessions").unwrap(), kb_section(sessions)),
        (
            KbName::new("files").unwrap(),
            kb_section(files_root.clone()),
        ),
    ]);
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon.clone()),
        },
        kb,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        terminal: TerminalSection {
            enabled: Some(socket.is_some()),
            runner_socket: socket.map(Path::to_path_buf),
            files: files.then(|| TerminalFilesSection {
                kb: Some("files".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    common::wait_docs_listed(addr, "sessions", 1).await;
    Stack {
        _tmp: tmp,
        addr,
        files: files_root,
    }
}

impl Stack {
    async fn get(&self, path: &str) -> Option<Value> {
        let resp = reqwest::get(format!("http://{}{path}", self.addr))
            .await
            .ok()?;
        resp.json().await.ok()
    }

    /// The `files` lane of the card, once the capture's files are stored.
    async fn lane(&self) -> Value {
        common::poll_until("the files of the session", || async {
            let card = self.get(&format!("/api/sessions/{SID}/card")).await?;
            (card["files"]["total"].as_u64()? > 0).then(|| card["files"].clone())
        })
        .await
    }

    async fn keep(&self, path: &str) -> (u16, Value) {
        let resp = reqwest::Client::new()
            .post(format!("http://{}/api/terms/files/keep", self.addr))
            .header("Origin", format!("http://{}", self.addr))
            .header("x-kb-intent", "terminal")
            .json(&json!({"session_id": SID, "path": path}))
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        (status, resp.json().await.unwrap_or_default())
    }

    /// Ask for `path`, expect this refusal, and nothing written.
    async fn refused(&self, path: &str, status: u16, urn: &str) {
        let (got, body) = self.keep(path).await;
        assert_eq!(
            (got, body["type"].as_str().unwrap_or_default()),
            (status, format!("urn:kb:errors:{urn}").as_str()),
            "{path}: {body}"
        );
        assert!(
            !self.files.join("kept").exists(),
            "{path}: nothing is written"
        );
    }
}

fn paths(lane: &Value) -> Vec<&str> {
    let left = lane["left"].as_array().unwrap();
    left.iter().map(|l| l["path"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn the_card_lists_what_the_session_made_and_left_without_a_terminal() {
    let st = boot(None, false).await;
    let lane = st.lane().await;
    // Not the README it changed, not the guide it edited, not the source file.
    assert_eq!(paths(&lane), ["report.html", "docs/plan.md"]);
    assert_eq!(lane["left_total"], 2);
    assert_eq!(lane["documents_total"], 0);
    assert_eq!(lane["left"][1]["at"], 1_796_119_200 + 120);
    assert!(lane["left"][0].get("kept").is_none());
}

/// A `cd` into a part of the project does not hide what lies beside it, and
/// what a helper wrote is listed although the session read it after.
#[tokio::test]
async fn a_session_that_moved_and_had_a_helper_lists_from_where_it_began() {
    let mut lines: Vec<String> = transcript().lines().map(str::to_string).collect();
    let here = format!("\"cwd\":\"{CWD}\"");
    let part = format!("\"cwd\":\"{CWD}/web\"");
    for line in &mut lines[1..] {
        assert!(line.contains(&here));
        *line = line.replace(&here, &part);
    }
    let report = format!("{CWD}/docs/by-helper.md");
    lines.push(
        json!({
            "type": "assistant", "sessionId": SID, "cwd": format!("{CWD}/web"),
            "timestamp": "2026-12-01T10:20:00Z",
            "message": {"role": "assistant", "model": "model-x", "content": [
                {"type": "tool_use", "id": "look", "name": "Read",
                 "input": {"file_path": report}}]},
        })
        .to_string(),
    );
    let helper = kb_core::sessions::SubagentDigest {
        agent_id: "helper-1".to_string(),
        files: vec![kb_core::sessions::SubagentFileEntry {
            path: report,
            action: "write".to_string(),
        }],
        ..Default::default()
    };
    let block = kb_core::sessions::render_subagents_block(&[helper]);
    let capture = common::wrap_transcript(SID, &lines.join("\n"))
        .replace("</body>", &format!("{block}\n</body>"));

    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.set("docs/by-helper.md", Answer::Doc("# Found\n".to_string()));
    let st = boot_with(&capture, Some(&fake.socket), true).await;
    let lane = st.lane().await;
    assert_eq!(
        paths(&lane),
        ["report.html", "docs/plan.md", "docs/by-helper.md"]
    );
    let (status, kept) = st.keep("docs/by-helper.md").await;
    assert_eq!(status, 200, "{kept}");
    assert_eq!(fake.asked()[0]["cwd"], CWD);
}

#[tokio::test]
async fn a_kept_document_reads_is_found_and_is_replaced_when_kept_again() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let first = "# The plan\n\nBuild the zanzibar bridge.\n";
    fake.set("docs/plan.md", Answer::Doc(first.to_string()));
    let st = boot(Some(&fake.socket), true).await;
    st.lane().await;

    let (status, kept) = st.keep("docs/plan.md").await;
    assert_eq!(status, 200, "{kept}");
    assert_eq!(kept["kb"], "files");
    let rel = kept["source_relative"].as_str().unwrap().to_string();
    let file = st.files.join(&rel);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), first);
    // The folder is the one of the capture.
    let asked = fake.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["cwd"], CWD);
    assert_eq!(asked[0]["path"], "docs/plan.md");

    let lane = st.lane().await;
    assert_eq!(lane["left"][1]["kept"], kept);
    assert!(lane["left"][0].get("kept").is_none());

    // A document like any other: found by its words.
    let id = ArtifactId::from_path(&rel).as_str().to_string();
    common::poll_until("the kept document found by its words", || async {
        let hits = st
            .get("/api/search?q=zanzibar&kb=files&mode=keyword")
            .await?;
        hits.to_string().contains(&id).then_some(())
    })
    .await;
    let from = st
        .get(&format!("/api/artifacts/files/{id}/sessions"))
        .await
        .unwrap();
    assert_eq!(from["written_by"]["session_id"], SID);
    assert_eq!(from["written_by"]["how"], "kept");
    assert_eq!(from["written_by"]["at"], kept["at"]);

    let snapshots = |n: usize| {
        let url = format!("/api/kb/files/artifacts/{id}/versions");
        let st = &st;
        common::poll_until("the versions of the kept document", move || {
            let url = url.clone();
            async move {
                let v = st.get(&url).await?;
                let index = v["versions"].as_array()?.iter();
                (index.filter(|x| x["source"] == "index").count() >= n).then_some(())
            }
        })
    };
    snapshots(1).await;
    let second = "# The plan\n\nBuild the zanzibar tunnel instead.\n";
    fake.set("docs/plan.md", Answer::Doc(second.to_string()));
    let (status, again) = st.keep("docs/plan.md").await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["source_relative"], rel.as_str());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), second);
    let copies = std::fs::read_dir(file.parent().unwrap()).unwrap().count();
    assert_eq!(copies, 1, "the first copy is replaced");
    snapshots(2).await;
}

#[tokio::test]
async fn a_file_that_cannot_be_kept_says_why_and_nothing_is_written() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    let st = boot(Some(&fake.socket), true).await;
    st.lane().await;

    // Not on the list: the runner is not even asked.
    for path in ["README.md", "docs/guide.md", "src/main.rs", "../x.md"] {
        st.refused(path, 404, "terminal-not-found").await;
    }
    st.refused("", 400, "bad-request").await;
    assert!(fake.asked().is_empty());

    // On the list, and gone from the folder.
    st.refused("docs/plan.md", 404, "terminal-not-found").await;
    assert_eq!(fake.asked().len(), 1);

    let secret = format!("# Keys\n\nAKIA{}\n", "IOSFODNN7ABCDEFG");
    fake.set("docs/plan.md", Answer::Doc(secret));
    st.refused("docs/plan.md", 422, "terminal-keep-secret")
        .await;
    fake.set("docs/plan.md", Answer::Doc("a\0b".to_string()));
    st.refused("docs/plan.md", 400, "bad-request").await;
    fake.set(
        "docs/plan.md",
        Answer::Refused(
            "bad-request",
            "bad request: unknown variant `fs_doc`, expected one of `list`, `launch`",
        ),
    );
    st.refused("docs/plan.md", 501, "terminal-runner-too-old")
        .await;
}

#[tokio::test]
async fn without_a_place_for_files_the_runner_is_not_asked() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path());
    fake.set("docs/plan.md", Answer::Doc("# Plan\n".to_string()));
    let st = boot(Some(&fake.socket), false).await;
    st.lane().await;
    st.refused("docs/plan.md", 409, "terminal-files-not-configured")
        .await;
    assert!(fake.asked().is_empty());
}
