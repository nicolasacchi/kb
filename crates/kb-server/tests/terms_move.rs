//! "Move here" (`/api/terms/move/{sid}`) over the REAL router with a FAKE runner:
//! what is asked of it and in which order, and what a page is told. No program is
//! started or stopped here; every session is synthetic.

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
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const KB: &str = "conversations";
const SID: &str = "11111111-2222-4333-8444-555555555555";
const TOKEN: &str = "test-token-fixture-deadbeef";
const SEEN: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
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

/// What the fake runner answers, and what it was asked.
struct Script {
    check: Value,
    end: Value,
    launch: Value,
    /// How long it takes to end the program.
    slow: Duration,
    /// The terminals it lists.
    rows: Vec<Value>,
    capabilities: Value,
    asked: Vec<Value>,
}

type Shared = Arc<Mutex<Script>>;

struct Daemon {
    addr: SocketAddr,
    script: Shared,
    _tmp: tempfile::TempDir,
}

fn ok(data: Value) -> Value {
    json!({"status": "ok", "data": data})
}

fn err(code: &str) -> Value {
    json!({"status": "err", "code": code, "message": "no"})
}

fn script() -> Script {
    Script {
        check: ok(json!({"seen": SEEN})),
        end: ok(json!({"gone": true, "cwd": "/work/proj"})),
        launch: ok(json!({"id": "new00001"})),
        slow: Duration::ZERO,
        rows: Vec::new(),
        capabilities: json!(["outside_end"]),
        asked: Vec::new(),
    }
}

async fn answer(stream: tokio::net::UnixStream, script: Shared) {
    let mut reader = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).await.is_err() {
        return;
    }
    let req: Value = serde_json::from_str(line.trim()).unwrap_or_default();
    let op = req["op"].as_str().unwrap_or_default().to_string();
    let (reply, wait) = {
        let mut s = script.lock().unwrap();
        s.asked.push(req);
        match op.as_str() {
            "outside_check" => (s.check.clone(), Duration::ZERO),
            "outside_end" => (s.end.clone(), s.slow),
            "launch" => (s.launch.clone(), Duration::ZERO),
            "list" => (ok(json!(s.rows)), Duration::ZERO),
            "session_holders" => (ok(json!({"holders": []})), Duration::ZERO),
            "ping" => (ok(json!({"capabilities": s.capabilities})), Duration::ZERO),
            _ => (err("not-found"), Duration::ZERO),
        }
    };
    tokio::time::sleep(wait).await;
    let mut stream = reader.into_inner();
    let _ = stream.write_all(format!("{reply}\n").as_bytes()).await;
}

async fn boot_with(script: Script, move_in: Option<bool>, saved: Option<String>) -> Daemon {
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("runner.sock");
    let source = tmp.path().join(KB);
    std::fs::create_dir_all(&source).unwrap();
    if let Some(html) = &saved {
        std::fs::write(source.join("session.html"), html).unwrap();
    }
    let name = format!("move-{}", tmp.path().file_name().unwrap().to_string_lossy());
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
            move_in,
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), TOKEN).unwrap();
    let script = Arc::new(Mutex::new(script));
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let shared = script.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(answer(stream, shared.clone()));
        }
    });
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    if saved.is_some() {
        common::wait_docs_listed(addr, KB, 1).await;
        common::poll_until("the session row to land", || async move {
            let url = format!("http://{addr}/api/sessions/{SID}");
            let resp = reqwest::get(url).await.ok()?;
            resp.status().is_success().then_some(())
        })
        .await;
    }
    Daemon {
        addr,
        script,
        _tmp: tmp,
    }
}

async fn boot(script: Script) -> Daemon {
    boot_with(script, Some(true), None).await
}

/// The end of a turn that says that nothing it started still runs.
fn nothing_runs() -> Value {
    json!({"background_known": true})
}

impl Daemon {
    async fn beat(&self, harness: &str, event: &str, detail: Value) {
        let body = json!({
            "v": 1, "session_id": SID, "harness": harness, "event": event,
            "at": chrono::Utc::now().timestamp().to_string(),
            "cwd": "/work/proj", "pid": 7, "detail": detail,
        });
        let resp = reqwest::Client::new()
            .post(format!("http://{}/api/sessions/beat", self.addr))
            .header("Origin", format!("http://{}", self.addr))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
    }

    fn url(&self) -> String {
        format!("http://{}/api/terms/move/{SID}", self.addr)
    }

    async fn look(&self) -> Value {
        let resp = reqwest::Client::new()
            .get(self.url())
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        resp.json().await.unwrap()
    }

    fn press_with(&self, body: Value) -> reqwest::RequestBuilder {
        reqwest::Client::new()
            .post(self.url())
            .header("Origin", format!("http://{}", self.addr))
            .header("x-kb-intent", "terminal")
            .json(&body)
    }

    /// Press the button; the number of the move.
    async fn press(&self) -> u64 {
        let resp = self.press_with(json!({"seen": SEEN})).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 202);
        let v: Value = resp.json().await.unwrap();
        assert_eq!(v["state"], "moving", "{v}");
        v["no"].as_u64().unwrap()
    }

    /// How move `no` went.
    async fn over(&self, no: u64) -> Value {
        for _ in 0..200 {
            let v = self.look().await;
            if v["state"] != "moving" {
                assert_eq!(v["last"]["no"], no, "{v}");
                return v["last"].clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the move did not end");
    }

    /// The ops that end or start something, in order.
    fn acts(&self) -> Vec<String> {
        let asked = &self.script.lock().unwrap().asked;
        let ops = asked.iter().filter_map(|r| r["op"].as_str());
        let acts = ops.filter(|op| matches!(*op, "outside_end" | "launch"));
        acts.map(str::to_string).collect()
    }

    fn asked(&self, op: &str) -> Vec<Value> {
        let asked = &self.script.lock().unwrap().asked;
        asked.iter().filter(|r| r["op"] == op).cloned().collect()
    }
}

#[tokio::test]
async fn an_idle_session_ends_there_and_then_starts_here() {
    for harness in AGENTS {
        let d = boot(script()).await;
        d.beat(harness, "turn_end", nothing_runs()).await;
        let v = d.look().await;
        assert_eq!(v["state"], "ready", "{harness}: {v}");
        assert_eq!(v["seen"], SEEN, "{v}");
        assert!(d.acts().is_empty(), "a look stops nothing");
        let last = d.over(d.press().await).await;
        assert_eq!(last["end"], "moved", "{harness}: {last}");
        assert_eq!(last["term"], "new00001", "{last}");
        assert!(!last.to_string().contains("/work"), "{last}");
        assert_eq!(d.acts(), ["outside_end", "launch"], "{harness}");
        let end = &d.asked("outside_end")[0];
        assert_eq!(end["harness"], harness, "{end}");
        assert_eq!(end["session_id"], SID, "{end}");
        assert_eq!(end["seen"], SEEN, "{end}");
        let launch = &d.asked("launch")[0];
        assert_eq!(launch["harness"], harness, "{launch}");
        assert_eq!(launch["resume_sid"], SID, "{launch}");
        assert_eq!(launch["cwd"], "/work/proj", "{launch}");
    }
}

#[tokio::test]
async fn nothing_starts_before_the_program_is_gone() {
    for (end, came) in [
        (
            ok(json!({"gone": false, "cwd": "/work/proj"})),
            "still_there",
        ),
        (err("outside:asked"), "still_there"),
        (err("internal"), "unsure"),
        (ok(json!({"cwd": "/work/proj"})), "unsure"),
    ] {
        let mut s = script();
        s.end = end.clone();
        let d = boot(s).await;
        d.beat("claude", "turn_end", nothing_runs()).await;
        let last = d.over(d.press().await).await;
        assert_eq!(last["end"], came, "{end}: {last}");
        assert_eq!(d.acts(), ["outside_end"], "{end}");
    }
}

#[tokio::test]
async fn a_refusal_of_the_runner_stops_nothing_and_says_why() {
    for (code, why) in [
        ("outside:busy", "in_use"),
        ("outside:input", "in_use"),
        ("outside:nobody", "not_found"),
        ("outside:folder", "no_folder"),
        ("outside:not_saved", "not_saved"),
        ("outside:two", "not_sure"),
        ("outside:unclear", "not_sure"),
        ("outside:terminal", "not_sure"),
        ("outside:unsupported", "not_sure"),
        ("bad-request", "not_sure"),
    ] {
        let mut s = script();
        s.end = err(code);
        let d = boot(s).await;
        d.beat("omp", "turn_end", nothing_runs()).await;
        let last = d.over(d.press().await).await;
        assert_eq!(last["end"], "nothing", "{code}: {last}");
        assert_eq!(last["why"], why, "{code}: {last}");
        assert!(d.asked("launch").is_empty(), "{code}");
    }
}

#[tokio::test]
async fn what_the_beats_do_not_say_or_say_otherwise_stops_nothing() {
    for harness in AGENTS {
        for (event, detail, state) in [
            // Nobody counted what it started.
            ("turn_end", json!({}), "no"),
            // Something it started still runs.
            (
                "turn_end",
                json!({"background": {"agent": 1}, "background_known": true}),
                "busy",
            ),
            ("turn_end", json!({"background": {"shell": 1}}), "busy"),
            ("prompt", json!({}), "busy"),
            ("blocked", json!({}), "busy"),
            // It has only started: whether it works is not known.
            ("start", json!({}), "no"),
            ("end", json!({}), "no"),
        ] {
            let d = boot(script()).await;
            d.beat(harness, event, detail.clone()).await;
            let v = d.look().await;
            assert_eq!(v["state"], state, "{harness} {event} {detail}: {v}");
            let last = d.over(d.press().await).await;
            assert_eq!(last["end"], "nothing", "{harness} {event}: {last}");
            assert!(d.asked("outside_check").is_empty(), "{harness} {event}");
            assert!(d.acts().is_empty(), "{harness} {event} {detail}");
        }
    }
}

#[tokio::test]
async fn a_session_nobody_has_heard_of_and_another_tool_are_left_alone() {
    let d = boot(script()).await;
    assert_eq!(d.look().await["state"], "no");
    d.over(d.press().await).await;
    for harness in ["codex", "opencode", "grok"] {
        d.beat(harness, "turn_end", nothing_runs()).await;
        assert_eq!(d.look().await["state"], "no", "{harness}");
        d.over(d.press().await).await;
    }
    assert!(d.acts().is_empty());
}

#[tokio::test]
async fn one_that_is_not_saved_is_not_stopped() {
    let d = boot(script()).await;
    d.beat("omp", "turn_end", nothing_runs()).await;
    let body = json!({
        "v": 1, "session_id": SID, "harness": "omp", "event": "status",
        "at": chrono::Utc::now().timestamp().to_string(),
        "status": {"save": {"state": "behind", "since": 1_800_000_000, "copy": true}},
    });
    let resp = reqwest::Client::new()
        .post(format!("http://{}/api/sessions/beat", d.addr))
        .header("Origin", format!("http://{}", d.addr))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v = d.look().await;
    assert_eq!(v["why"], "not_saved", "{v}");
    let last = d.over(d.press().await).await;
    assert_eq!(last["why"], "not_saved", "{last}");
    assert!(d.acts().is_empty());
}

#[tokio::test]
async fn with_every_place_taken_nothing_is_stopped() {
    let mut s = script();
    let row = |n: u32| {
        json!({
            "id": format!("full{n:04}"), "harness": "omp", "cwd": "/work", "pane_pid": 50 + n,
            "cols": 120, "rows": 40, "pane_dead": false,
        })
    };
    s.rows = (0..8).map(row).collect();
    let d = boot(s).await;
    d.beat("claude", "turn_end", nothing_runs()).await;
    let last = d.over(d.press().await).await;
    assert_eq!(last["end"], "nothing", "{last}");
    assert_eq!(last["why"], "no_room", "{last}");
    assert!(d.acts().is_empty());
}

#[tokio::test]
async fn a_double_press_is_one_stop_and_one_start() {
    let mut s = script();
    s.slow = Duration::from_millis(400);
    let d = boot(s).await;
    d.beat("claude", "turn_end", nothing_runs()).await;
    let (one, two) = tokio::join!(d.press(), d.press());
    assert_eq!(one, two);
    let last = d.over(one).await;
    assert_eq!(last["end"], "moved", "{last}");
    // One that comes late is that move too.
    assert_eq!(d.press().await, one);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(d.acts(), ["outside_end", "launch"]);
}

#[tokio::test]
async fn a_page_that_goes_away_changes_nothing_about_the_move() {
    let mut s = script();
    s.slow = Duration::from_millis(500);
    let d = boot(s).await;
    d.beat("omp", "turn_end", nothing_runs()).await;
    // The client is dropped with its connection as soon as it has the answer,
    // long before the program is gone.
    let no = d.press().await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(d.acts(), ["outside_end", "launch"]);
    assert_eq!(d.over(no).await["end"], "moved");
}

#[tokio::test]
async fn one_that_ended_there_and_did_not_start_here_can_go_on_by_hand() {
    let mut s = script();
    s.launch = err("internal");
    let d = boot(s).await;
    d.beat("claude", "turn_end", nothing_runs()).await;
    let last = d.over(d.press().await).await;
    assert_eq!(last["end"], "stopped", "{last}");
    // Its row is over, so the page offers "Go on" and the start is not refused.
    let url = format!("http://{}/api/sessions/live-status", d.addr);
    let v: Value = reqwest::get(url).await.unwrap().json().await.unwrap();
    let rows = v["sessions"].as_array().unwrap();
    let row = rows.iter().find(|r| r["session_id"] == SID);
    assert!(
        row.is_none_or(|r| r["state"] == "finished" && r["place"].is_null()),
        "{row:?}"
    );
}

/// The capture of the session; `root`: the session that started it as a helper.
fn saved(root: Option<&str>) -> String {
    common::capture_html(&common::Captured {
        sid: SID,
        prompt: "Tidy the notes",
        cwd: "/work/proj",
        at: chrono::Utc::now().timestamp() - 60,
        root,
        ..Default::default()
    })
}

#[tokio::test]
async fn a_helper_of_another_session_is_not_moved() {
    let d = boot_with(script(), Some(true), Some(saved(None))).await;
    d.beat("claude", "turn_end", nothing_runs()).await;
    assert_eq!(d.look().await["state"], "ready");

    let d = boot_with(script(), Some(true), Some(saved(Some("s-boss")))).await;
    d.beat("claude", "turn_end", nothing_runs()).await;
    assert_eq!(d.look().await["state"], "no");
    let resp = d.press_with(json!({"seen": SEEN})).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: Value = resp.json().await.unwrap();
    assert_eq!(v["state"], "no", "{v}");
    assert!(d.acts().is_empty());
}

#[tokio::test]
async fn the_look_says_what_the_runner_saw() {
    for (code, state, why) in [
        ("outside:busy", "busy", Value::Null),
        ("outside:input", "busy", Value::Null),
        ("outside:nobody", "no", json!("not_found")),
        ("outside:two", "no", json!("not_sure")),
        ("outside:asked", "no", json!("not_sure")),
        ("internal", "no", json!("not_sure")),
    ] {
        let mut s = script();
        s.check = err(code);
        let d = boot(s).await;
        d.beat("claude", "turn_end", nothing_runs()).await;
        let v = d.look().await;
        assert_eq!(v["state"], state, "{code}: {v}");
        assert_eq!(v["why"], why, "{code}: {v}");
        assert!(v.get("seen").is_none(), "{code}: {v}");
    }
}

#[tokio::test]
async fn while_it_is_off_the_runner_is_never_asked() {
    for off in [None, Some(false)] {
        let d = boot_with(script(), off, None).await;
        d.beat("claude", "turn_end", nothing_runs()).await;
        let get = reqwest::Client::new()
            .get(d.url())
            .header("x-kb-intent", "terminal");
        for req in [get, d.press_with(json!({"seen": SEEN}))] {
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 404);
            let v: Value = resp.json().await.unwrap();
            assert_eq!(v["type"], "urn:kb:errors:terminal-move-disabled", "{v}");
        }
        assert!(d.asked("outside_check").is_empty());
        assert!(d.acts().is_empty());
    }
}

#[tokio::test]
async fn only_a_page_of_kb_can_press() {
    let d = boot(script()).await;
    d.beat("claude", "turn_end", nothing_runs()).await;
    let body = json!({"seen": SEEN});
    let bare = || reqwest::Client::new().post(d.url()).json(&body);
    let own = format!("http://{}", d.addr);
    for (what, req) in [
        // A program on this machine: loopback opens nothing here.
        ("loopback", bare()),
        ("no origin", bare().header("x-kb-intent", "terminal")),
        ("no intent", bare().header("Origin", own.as_str())),
        (
            "an artifact",
            bare()
                .header("Origin", "http://x.artifacts.localhost")
                .header("x-kb-intent", "terminal"),
        ),
        (
            "a token",
            bare()
                .header("Origin", own.as_str())
                .header("x-kb-intent", "terminal")
                .header("Authorization", format!("Bearer {TOKEN}")),
        ),
    ] {
        assert_eq!(req.send().await.unwrap().status().as_u16(), 403, "{what}");
    }
    let resp = reqwest::Client::new().get(d.url()).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 403, "the look needs the intent too");
    for bad in [
        json!({}),
        json!({"seen": ""}),
        json!({"seen": SEEN, "force": true}),
    ] {
        let resp = d.press_with(bad.clone()).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{bad}");
    }
    assert!(d.asked("outside_check").is_empty());
    assert!(d.acts().is_empty());
}

#[tokio::test]
async fn an_older_runner_is_offered_nowhere_and_stops_nothing() {
    let mut s = script();
    s.capabilities = json!(["launch_look"]);
    let old = json!({
        "status": "err", "code": "bad-request",
        "message": "bad request: unknown variant `outside_check`, expected one of `list`",
    });
    s.check = old.clone();
    s.end = old;
    let d = boot(s).await;
    d.beat("claude", "turn_end", nothing_runs()).await;
    assert_eq!(offered(&d).await, None);
    assert_eq!(d.look().await["state"], "no");
    let last = d.over(d.press().await).await;
    assert_eq!(last["end"], "nothing", "{last}");
    assert!(d.asked("launch").is_empty());
}

/// What the list says of it.
async fn offered(d: &Daemon) -> Option<bool> {
    let resp = reqwest::Client::new()
        .get(format!("http://{}/api/terms", d.addr))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    let v: Value = resp.json().await.unwrap();
    v["move_in"].as_bool()
}

#[tokio::test]
async fn the_list_offers_it_only_where_it_is_on_and_can_be_done() {
    assert_eq!(offered(&boot(script()).await).await, Some(true));
    let off = boot_with(script(), None, None).await;
    assert_eq!(offered(&off).await, None);
}
