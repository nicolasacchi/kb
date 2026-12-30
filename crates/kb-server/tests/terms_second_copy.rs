//! One session, one program: a session that still runs says so however long it has
//! been silent and after a restart of the daemon, and no start puts a second copy
//! on it unless it was asked for. Over the REAL router with a fake runner that
//! answers `session_holders`; every session is synthetic.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const KB: &str = "conversations";
const SID: &str = "11111111-2222-4333-8444-555555555555";
const NIGHT: i64 = 9 * 3600;
const TWO_DAYS: i64 = 48 * 3600;
const AGENTS: [&str; 2] = ["claude", "omp"];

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
    addr: SocketAddr,
    /// The terminals the runner lists; a launch adds one.
    rows: Arc<Mutex<Vec<Value>>>,
    launches: Arc<Mutex<Vec<Value>>>,
    _tmp: tempfile::TempDir,
}

fn err(code: &str, message: &str) -> Value {
    json!({"status": "err", "code": code, "message": message})
}

/// The runner of today: `rows` are its `holders`.
fn holders(rows: Value) -> Value {
    json!({"status": "ok", "data": {"holders": rows}})
}

fn held(harness: &str, place: &str) -> Value {
    holders(json!([{
        "harness": harness, "session_id": SID, "pid": 7, "started_unix": 1, "place": place,
    }]))
}

/// A runner from before `session_holders`.
fn old_runner() -> Value {
    err(
        "bad-request",
        "bad request: unknown variant `session_holders`, expected one of `list`, `launch`",
    )
}

fn spawn_runner(socket: &std::path::Path, answer: Value, d: &Daemon) {
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    let (rows, launches) = (d.rows.clone(), d.launches.clone());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let mut reader = tokio::io::BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).await.is_err() {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap_or_default();
            let reply = match req["op"].as_str().unwrap_or_default() {
                "session_holders" => answer.clone(),
                "list" => json!({"status": "ok", "data": rows.lock().unwrap().clone()}),
                "launch" => {
                    let mut seen = launches.lock().unwrap();
                    seen.push(req.clone());
                    let id = format!("new{:05}", seen.len());
                    rows.lock().unwrap().push(json!({
                        "id": id, "harness": req["harness"], "cwd": req["cwd"],
                        "pane_pid": 4242, "cols": 120, "rows": 40, "pane_dead": false,
                    }));
                    json!({"status": "ok", "data": {"id": id}})
                }
                _ => err("not-found", "no script"),
            };
            let mut stream = reader.into_inner();
            let _ = stream.write_all(format!("{reply}\n").as_bytes()).await;
        }
    });
}

/// A daemon whose runner answers `answer` to "who holds a session", over a corpus
/// with the captures `saved`.
async fn boot(answer: Value, saved: &[String]) -> Daemon {
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("runner.sock");
    let source = tmp.path().join(KB);
    std::fs::create_dir_all(&source).unwrap();
    for (n, html) in saved.iter().enumerate() {
        std::fs::write(source.join(format!("session-{n}.html")), html).unwrap();
    }
    let name = format!("copy-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb.insert(KbName::new(KB).unwrap(), section(source));
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(name.clone()),
        },
        kb,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        terminal: TerminalSection {
            enabled: Some(true),
            runner_socket: Some(socket.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), name);
    let mut d = Daemon {
        addr: ([127, 0, 0, 1], 0).into(),
        rows: Default::default(),
        launches: Default::default(),
        _tmp: tmp,
    };
    spawn_runner(&socket, answer, &d);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    d.addr = addr;
    common::wait_http_up(addr).await;
    if !saved.is_empty() {
        common::wait_docs_listed(addr, KB, saved.len()).await;
        common::poll_until("the session row to land", || async move {
            let url = format!("http://{addr}/api/sessions/{SID}");
            let resp = reqwest::get(url).await.ok()?;
            resp.status().is_success().then_some(())
        })
        .await;
    }
    d
}

impl Daemon {
    /// A beat of a program that names no terminal, true since `age` seconds.
    async fn beat(&self, harness: &str, event: &str, pid: i64, age: i64) {
        self.beat_in(harness, event, pid, age, None).await;
    }

    /// The same from a program that names the terminal `term`.
    async fn beat_in(&self, harness: &str, event: &str, pid: i64, age: i64, term: Option<&str>) {
        let at = chrono::Utc::now().timestamp() - age;
        let mut body = json!({
            "v": 1, "session_id": SID, "harness": harness, "event": event,
            "at": at.to_string(), "cwd": "/work/proj", "pid": pid, "detail": {},
        });
        if let Some(term) = term {
            body["term"] = json!(term);
        }
        let resp = reqwest::Client::new()
            .post(format!("http://{}/api/sessions/beat", self.addr))
            .header("Origin", format!("http://{}", self.addr))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
    }

    /// The session's row of `live-status`.
    async fn row(&self) -> Option<Value> {
        let url = format!("http://{}/api/sessions/live-status", self.addr);
        let v: Value = reqwest::get(url).await.unwrap().json().await.unwrap();
        let rows = v["sessions"].as_array().unwrap();
        rows.iter().find(|r| r["session_id"] == SID).cloned()
    }

    async fn place(&self) -> Option<String> {
        let row = self.row().await.expect("a row of the session");
        row["place"].as_str().map(str::to_string)
    }

    /// `POST /api/terms` with `more` over the harness and the folder.
    async fn start(&self, harness: &str, more: Value) -> (u16, Value) {
        let mut body = json!({"harness": harness, "cwd": "/work/proj"});
        let fields = body.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        let resp = reqwest::Client::new()
            .post(format!("http://{}/api/terms", self.addr))
            .header("Origin", format!("http://{}", self.addr))
            .header("x-kb-intent", "terminal")
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        (status, resp.json().await.unwrap_or_default())
    }

    fn launched(&self) -> usize {
        self.launches.lock().unwrap().len()
    }

    /// Both ways to go on with the session are refused, and nothing starts.
    async fn refuses(&self, harness: &str, place: &str) {
        let before = self.launched();
        for key in ["resume_sid", "handoff_from"] {
            for more in [
                json!({ (key): SID }),
                json!({ (key): SID, "second_copy": false }),
            ] {
                let (status, v) = self.start(harness, more).await;
                assert_eq!(status, 409, "{harness} {key}: {v}");
                assert_eq!(v["type"], "urn:kb:errors:session-running", "{v}");
                assert_eq!(v["reason"], place, "{v}");
            }
        }
        assert_eq!(self.launched(), before, "nothing was launched");
    }
}

/// The capture of the session, saved `age` seconds ago.
fn saved(harness: &str, age: i64) -> String {
    let html = common::capture_html(&common::Captured {
        sid: SID,
        prompt: "Tidy the notes",
        cwd: "/work/proj",
        at: chrono::Utc::now().timestamp() - age - 60,
        ..Default::default()
    });
    let head = format!("<head><meta name=\"kb-harness\" content=\"{harness}\">");
    html.replacen("<head>", &head, 1)
}

#[tokio::test]
async fn a_silent_session_still_runs_outside_and_is_not_started_twice() {
    for harness in AGENTS {
        for age in [NIGHT, TWO_DAYS] {
            let d = boot(held(harness, "outside"), &[]).await;
            d.beat(harness, "turn_end", 7, age).await;
            let place = d.place().await;
            assert_eq!(place.as_deref(), Some("outside"), "{harness} {age}");
            d.refuses(harness, "outside").await;
            let (_, v) = d.start(harness, json!({"resume_sid": SID})).await;
            assert_eq!(
                v["detail"], "It still runs outside kb. End it there first.",
                "{v}"
            );
            // "Go on here anyway".
            let more = json!({"resume_sid": SID, "second_copy": true});
            let (status, v) = d.start(harness, more).await;
            assert_eq!(status, 201, "{v}");
            assert_eq!(d.launched(), 1);
        }
    }
}

#[tokio::test]
async fn after_a_restart_no_beat_is_needed_to_know_that_it_runs() {
    for harness in AGENTS {
        for age in [NIGHT, TWO_DAYS] {
            let d = boot(held(harness, "outside"), &[saved(harness, age)]).await;
            let row = d.row().await.expect("a row from its capture");
            assert_eq!(row["source"], "capture", "{row}");
            assert_eq!(row["harness"], harness, "{row}");
            assert_eq!(row["place"], "outside", "{row}");
            assert!(!row.to_string().contains("\"pid\""), "{row}");
            d.refuses(harness, "outside").await;
        }
    }
}

#[tokio::test]
async fn one_that_runs_in_a_terminal_of_kb_is_not_started_twice_either() {
    for harness in AGENTS {
        let d = boot(held(harness, "inside"), &[]).await;
        d.refuses(harness, "inside").await;
        let d = boot(held(harness, "unknown"), &[]).await;
        d.refuses(harness, "unknown").await;
    }
}

#[tokio::test]
async fn one_silent_for_a_night_in_its_own_terminal_is_no_helper_there() {
    for harness in AGENTS {
        let d = boot(held(harness, "inside"), &[]).await;
        let (status, v) = d.start(harness, json!({})).await;
        assert_eq!(status, 201, "{v}");
        let term = v["id"].as_str().unwrap().to_string();
        // The list tells the daemon which program is in the terminal.
        let url = format!("http://{}/api/terms", d.addr);
        let get = reqwest::Client::new()
            .get(url)
            .header("Origin", format!("http://{}", d.addr))
            .header("x-kb-intent", "terminal");
        assert_eq!(get.send().await.unwrap().status().as_u16(), 200);
        // A turn was cut off there, and nothing was heard since.
        d.beat_in(harness, "start", 4242, NIGHT, Some(&term)).await;
        let row = d.row().await.unwrap();
        assert_eq!(row["state"], "presumed_ended", "{row}");
        assert_eq!(row["place"], "terminal", "{row}");
        assert_eq!(row["term"], term, "{row}");
        d.refuses(harness, "inside").await;
    }
}

#[tokio::test]
async fn a_session_nobody_holds_goes_on_whatever_its_beats_said() {
    for harness in AGENTS {
        // Its window was closed: the program could not say its end.
        let d = boot(holders(json!([])), &[]).await;
        d.beat(harness, "turn_end", 7, 600).await;
        assert_eq!(d.place().await, None, "{harness}");
        let (status, v) = d.start(harness, json!({"resume_sid": SID})).await;
        assert_eq!(status, 201, "{v}");
    }
}

#[tokio::test]
async fn another_tool_that_takes_the_session_over_makes_a_new_one() {
    for (from, to) in [("claude", "omp"), ("omp", "claude")] {
        let d = boot(held(from, "outside"), &[]).await;
        d.beat(from, "turn_end", 7, 600).await;
        let (status, v) = d.start(to, json!({"handoff_from": SID})).await;
        assert_eq!(status, 201, "{from} to {to}: {v}");
    }
}

#[tokio::test]
async fn two_quick_starts_are_one_program() {
    for harness in AGENTS {
        // The program that was started has not written down its session yet.
        let d = boot(holders(json!([])), &[]).await;
        let (status, v) = d.start(harness, json!({"resume_sid": SID})).await;
        assert_eq!(status, 201, "{v}");
        d.refuses(harness, "inside").await;
        // It did not start after all: its terminal is over.
        d.rows.lock().unwrap()[0]["pane_dead"] = json!(true);
        let (status, v) = d.start(harness, json!({"resume_sid": SID})).await;
        assert_eq!(status, 201, "{v}");
    }
}

#[tokio::test]
async fn a_session_handed_to_another_tool_can_still_go_on_in_its_own() {
    for (own, other) in [("claude", "omp"), ("omp", "claude")] {
        let d = boot(holders(json!([])), &[]).await;
        d.beat(own, "turn_end", 7, 600).await;
        let (status, v) = d.start(other, json!({"handoff_from": SID})).await;
        assert_eq!(status, 201, "{v}");
        // What started is a session of its own: nothing holds this one.
        let (status, v) = d.start(own, json!({"resume_sid": SID})).await;
        assert_eq!(status, 201, "{own}: {v}");
    }
}

#[tokio::test]
async fn a_start_whose_session_ended_since_is_in_nobodys_way() {
    for harness in AGENTS {
        let d = boot(holders(json!([])), &[]).await;
        let (status, v) = d.start(harness, json!({"resume_sid": SID})).await;
        assert_eq!(status, 201, "{v}");
        d.refuses(harness, "inside").await;
        // It went on to another session in that terminal, which still runs.
        tokio::time::sleep(std::time::Duration::from_millis(2_100)).await;
        d.beat(harness, "end", 7, 0).await;
        let (status, v) = d.start(harness, json!({"resume_sid": SID})).await;
        assert_eq!(status, 201, "{harness}: {v}");
    }
}

#[tokio::test]
async fn the_late_end_of_an_old_program_leaves_the_session_alive() {
    for harness in AGENTS {
        let d = boot(old_runner(), &[]).await;
        d.beat(harness, "start", 10, 30).await;
        d.beat(harness, "start", 20, 20).await;
        d.beat(harness, "end", 10, 10).await;
        let row = d.row().await.unwrap();
        assert_ne!(row["state"], "finished", "{row}");
        assert_eq!(row["place"], "outside", "{row}");
        d.beat(harness, "end", 20, 5).await;
        assert_eq!(d.row().await.unwrap()["state"], "finished");
    }
}

#[tokio::test]
async fn with_an_older_runner_the_beats_decide() {
    for harness in AGENTS {
        let d = boot(old_runner(), &[]).await;
        d.beat(harness, "turn_end", 7, 600).await;
        assert_eq!(d.place().await.as_deref(), Some("outside"), "{harness}");
        d.refuses(harness, "outside").await;

        let d = boot(old_runner(), &[]).await;
        d.beat(harness, "turn_end", 7, NIGHT).await;
        assert_eq!(d.place().await, None, "{harness}");
        let (status, v) = d.start(harness, json!({"resume_sid": SID})).await;
        assert_eq!(status, 201, "{v}");
    }
}
