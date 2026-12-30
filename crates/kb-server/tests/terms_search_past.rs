//! `POST /api/terms/search/past` over the REAL router and a real index: one
//! text in the captured conversations. The rows of the shared gate tables are in
//! `terms_gate.rs`; how a capture is read is unit-tested beside the route
//! (`terminal/search_past.rs`). Every transcript is synthetic.

mod common;

use common::fake_runner::{spawn_fake, Fake, DEFAULT_CWD, PANE_PID, TERM_ID};
use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;

const FIXTURE_TOKEN: &str = "test-token-fixture-deadbeef";
const KB: &str = "conversations";
const KEY: &str = concat!("AKIA", "ABCDEFGHIJKLMNOP");

fn section(path: std::path::PathBuf) -> KbSection {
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
        memory_scope: Some("global".into()),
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

struct Daemon {
    fake: Fake,
    _tmp: tempfile::TempDir,
    addr: SocketAddr,
}

/// A daemon over one corpus of `files`, with every one of `sessions` known.
async fn boot(files: &[(String, String)], sessions: &[&str]) -> Daemon {
    let fake = spawn_fake();
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join(KB);
    std::fs::create_dir_all(&source).unwrap();
    for (name, html) in files {
        std::fs::write(source.join(name), html).unwrap();
    }
    let daemon_name = format!("past-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb.insert(KbName::new(KB).unwrap(), section(source));
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        kb,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        terminal: TerminalSection {
            enabled: Some(true),
            runner_socket: Some(fake.socket.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    common::wait_docs_listed(addr, KB, files.len()).await;
    for sid in sessions {
        common::poll_until("the session rows to land", || async move {
            let url = format!("http://{addr}/api/sessions/{sid}");
            let resp = reqwest::get(url).await.ok()?;
            resp.status().is_success().then_some(())
        })
        .await;
    }
    Daemon {
        fake,
        _tmp: tmp,
        addr,
    }
}

impl Daemon {
    /// POST as the web app sends it.
    fn request(&self, body: String) -> reqwest::RequestBuilder {
        reqwest::Client::new()
            .post(format!("http://{}/api/terms/search/past", self.addr))
            .header("Origin", format!("http://{}", self.addr))
            .header("x-kb-intent", "terminal")
            .header("Content-Type", "application/json")
            .body(body)
    }

    async fn find(&self, text: &str) -> Value {
        let body = json!({ "text": text }).to_string();
        let resp = self.request(body).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(resp.headers()["cache-control"], "no-store");
        resp.json().await.unwrap()
    }

    async fn get(&self, path: &str) -> Value {
        let url = format!("http://{}{path}", self.addr);
        reqwest::get(url).await.unwrap().json().await.unwrap()
    }

    /// Bind `sid` to the runner's terminal, as its own program would.
    async fn bind(&self, sid: &str) {
        let list = reqwest::Client::new()
            .get(format!("http://{}/api/terms", self.addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(list.status().as_u16(), 200);
        let beat = json!({
            "v": 1, "session_id": sid, "harness": "claude", "event": "start",
            "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "cwd": DEFAULT_CWD, "pid": PANE_PID, "term": TERM_ID, "detail": {},
        });
        let resp = reqwest::Client::new()
            .post(format!("http://{}/api/sessions/beat", self.addr))
            .header("Origin", "http://localhost:4000")
            .json(&beat)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
    }
}

fn uuid(n: u32) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}

fn turn_id(n: u32) -> String {
    kb_core::sessions::view::turn_id_from_uuid(&uuid(n))
}

/// A prompt of `sid` that somebody typed at `hour`:00.
fn prompt(sid: &str, n: u32, hour: u32, text: &str) -> Value {
    json!({
        "type": "user", "sessionId": sid, "promptSource": "typed", "uuid": uuid(n),
        "cwd": "/work/proj", "timestamp": format!("2026-06-01T{hour:02}:00:00Z"),
        "message": {"role": "user", "content": text},
    })
}

/// A capture taken at `hour`:00, as `(file name, html)`.
fn capture(sid: &str, hour: u32, records: &[Value]) -> (String, String) {
    let jsonl: String = records.iter().map(|r| format!("{r}\n")).collect();
    let escaped = jsonl
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Session transcript {sid}</title>\
         <meta name=\"kb-category\" content=\"memory-session\">\
         <meta name=\"kb-session\" content=\"{sid}\"></head><body>\
         <h1>Session transcript {sid}</h1><pre>{escaped}</pre></body></html>"
    );
    (format!("session-20260601T{hour:02}0000Z-{sid}.html"), html)
}

/// `(session, its lines' texts)` in the answer's order.
fn found(reply: &Value) -> Vec<(&str, Vec<&str>)> {
    let sessions = reply["sessions"].as_array().unwrap();
    sessions
        .iter()
        .map(|s| {
            let lines = s["lines"].as_array().unwrap();
            let texts = lines.iter().map(|l| l["text"].as_str().unwrap());
            (s["session_id"].as_str().unwrap(), texts.collect())
        })
        .collect()
}

#[tokio::test]
async fn a_text_is_found_once_per_conversation_in_its_newest_capture_and_its_whole_chain() {
    let first = prompt("twice", 1, 10, "where is the quokka den");
    let later = prompt("twice", 2, 11, "the quokka den moved");
    let header = json!({
        "sessionId": "chain-p02", "type": "adapter-meta", "harness": "claude",
        "segmentOf": "chain", "segmentIdx": 2, "rawSessionId": "chain",
    });
    let d = boot(
        &[
            // One conversation, captured two times: the second one has it all.
            capture("twice", 10, std::slice::from_ref(&first)),
            capture("twice", 11, &[first, later]),
            // One conversation in two parts.
            capture("chain", 12, &[prompt("chain", 3, 12, "a quokka den, one")]),
            capture(
                "chain-p02",
                13,
                &[header, prompt("chain-p02", 4, 13, "Quokka Den, two")],
            ),
            // It has the words, not the text.
            capture("words", 14, &[prompt("words", 5, 14, "den of a quokka")]),
            (
                "page.html".to_string(),
                "<html><head><title>Quokka den</title></head><body>a quokka den</body></html>"
                    .to_string(),
            ),
        ],
        &["twice", "chain", "chain-p02", "words"],
    )
    .await;

    // A session is known from its first capture on: wait for the second one too.
    let reply = common::poll_until("every capture to be enriched", || async {
        let reply = d.find("quokka den").await;
        let lines: usize = found(&reply).iter().map(|(_, lines)| lines.len()).sum();
        (lines == 4).then_some(reply)
    })
    .await;
    assert_eq!(
        found(&reply),
        [
            ("chain", vec!["a quokka den, one", "Quokka Den, two"]),
            (
                "twice",
                vec!["where is the quokka den", "the quokka den moved"]
            ),
        ],
        "{reply}"
    );
    assert_eq!(reply["schema"], "kb-term-search-past/1");
    assert_eq!(reply["more"], false);
    assert_eq!(reply["partial"], false);
    let twice = &reply["sessions"][1];
    assert_eq!(twice["kb"], KB);
    assert_eq!(twice["title"], "where is the quokka den");
    assert_eq!(twice["project"], "proj");
    assert_eq!(twice["harness"], "claude");
    assert_eq!(twice["open_term"], Value::Null);
    assert_eq!(
        twice["lines"][1],
        json!({"turn": turn_id(2), "role": "user", "text": "the quokka den moved",
               "left_behind": false})
    );
    let ended = |s: &Value| s["ended_unix"].as_i64().unwrap();
    assert_eq!(ended(&reply["sessions"][0]) - ended(twice), 2 * 3600);

    // The runner has no part in it.
    let asked = d.fake.reqs.lock().unwrap().clone();
    assert!(asked.iter().all(|r| r["op"] != "search"), "{asked:?}");
    let nothing = d.find("no such words anywhere").await;
    assert!(found(&nothing).is_empty(), "{nothing}");
}

#[tokio::test]
async fn what_was_left_behind_is_found_and_labeled() {
    let after = |parent: Option<u32>, mut record: Value| {
        record["parentUuid"] = parent.map(uuid).into();
        record
    };
    let d = boot(
        &[
            capture(
                "back",
                10,
                &[
                    after(None, prompt("back", 1, 7, "start")),
                    after(Some(1), prompt("back", 2, 8, "dig for the bilby")),
                    after(Some(1), prompt("back", 3, 9, "climb for the glider")),
                ],
            ),
            capture("other", 11, &[prompt("other", 4, 11, "nothing of it")]),
        ],
        &["back", "other"],
    )
    .await;
    // The words are in no lane of the index: the capture is found because it
    // says that it left something behind.
    let reply = common::poll_until("the capture to be enriched", || async {
        let reply = d.find("the bilby").await;
        (!found(&reply).is_empty()).then_some(reply)
    })
    .await;
    assert_eq!(found(&reply), [("back", vec!["dig for the bilby"])]);
    assert_eq!(reply["sessions"][0]["lines"][0]["left_behind"], true);
    let live = d.find("the glider").await;
    assert_eq!(found(&live), [("back", vec!["climb for the glider"])]);
    assert_eq!(live["sessions"][0]["lines"][0]["left_behind"], false);
    // The search over the documents does not have it, asked for sessions too.
    let hits = |q: &str| {
        let url =
            format!("/api/search?q={q}&mode=keyword&kb={KB}&category=memory-session&limit=10");
        let d = &d;
        async move { d.get(&url).await["hits"].as_array().unwrap().len() }
    };
    assert_eq!((hits("glider").await, hits("bilby").await), (1, 0));
}

#[tokio::test]
async fn the_answer_names_the_open_terminal_and_holds_no_secret() {
    let line = format!("the wombat bucket opens with {KEY} only");
    let d = boot(
        &[
            capture("runs", 10, &[prompt("runs", 1, 10, &line)]),
            capture("over", 11, &[prompt("over", 2, 11, "a wombat bucket")]),
        ],
        &["runs", "over"],
    )
    .await;
    d.bind("runs").await;

    let reply = d.find("wombat bucket").await;
    let terms: Vec<(&str, &Value)> = reply["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["session_id"].as_str().unwrap(), &s["open_term"]))
        .collect();
    assert_eq!(terms, [("over", &Value::Null), ("runs", &json!(TERM_ID))]);
    // Not in a line, and not in the title, which is the first prompt here.
    assert!(!reply.to_string().contains(KEY), "{reply}");
    let line = found(&reply)[1].1[0];
    assert!(line.starts_with("the wombat bucket opens with ["), "{line}");
}

#[tokio::test]
async fn the_text_is_noted_nowhere() {
    let d = boot(
        &[capture("one", 10, &[prompt("one", 1, 10, "a numbat")])],
        &["one"],
    )
    .await;
    assert_eq!(found(&d.find("numbat").await).len(), 1);
    assert!(found(&d.find("nosuchnumbat").await).is_empty());
    // An ordinary search is noted, so what stands before it would be too.
    d.get(&format!("/api/search?q=ordinary&mode=keyword&kb={KB}"))
        .await;
    let noted = common::poll_until("the ordinary search to be noted", || async {
        let rows = d.get(&format!("/api/kb/{KB}/queries?limit=50")).await;
        (!rows.as_array()?.is_empty()).then_some(rows)
    })
    .await;
    let asked: Vec<&str> = noted
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["q"].as_str().unwrap())
        .collect();
    assert_eq!(asked, ["ordinary"]);
    let zero = d.get("/api/queries/zero-hit").await;
    assert!(!zero.to_string().contains("numbat"), "{zero}");
}

#[tokio::test]
async fn token_callers_and_bad_texts_are_refused_and_no_refusal_repeats_the_text() {
    let d = boot(
        &[capture("one", 10, &[prompt("one", 1, 10, "a numbat")])],
        &["one"],
    )
    .await;
    const SENTINEL: &str = "synthetic-past-sentinel";
    let body = |text: &str| json!({ "text": text }).to_string();
    let resp = d
        .request(body(SENTINEL))
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    assert!(resp
        .text()
        .await
        .unwrap()
        .contains("terminal-token-refused"));

    for (body, status) in [
        (String::new(), 400),
        ("{}".to_string(), 400),
        (format!("{{\"text\":\"{SENTINEL}\",\"kb\":\"x\"}}"), 400),
        (body("a"), 400),
        (body("  a  "), 400),
        (body(&format!("{SENTINEL}\n")), 400),
        (body(&format!("{SENTINEL}{}", "x".repeat(200))), 400),
        (body(&SENTINEL.repeat(400)), 413),
    ] {
        let resp = d.request(body).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), status);
        let said = resp.text().await.unwrap();
        assert!(!said.contains(SENTINEL), "a refusal repeats the text");
    }
    // A text without a word is allowed; the index has nothing for it.
    assert!(found(&d.find("=> {}").await).is_empty());
}
