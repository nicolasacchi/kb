//! BPH-S2 — the pause wire over the REAL router with a FAKE unix runner:
//! the reload requirement (a paused terminal keeps its reason and a resume
//! object across a page reload and across a runner that forgot it), the reap
//! writing its ledger `remove` row, the resume and keep routes, and the typed
//! refusals. Rows are compared with the shared golden
//! `tests/fixtures/terms-pause-v1.json`; runner shapes come from
//! `tests/fixtures/runner-pause-v1.json`.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalPauseSection, TerminalSection,
    UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::terminal_pause::ledger::{Row, TermPauseLedger};
use kb_core::types::KbName;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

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

struct FakeRunner {
    reqs: Arc<Mutex<Vec<serde_json::Value>>>,
    socket: std::path::PathBuf,
}

/// A fake runner answering one scripted JSON line per op; any other op gets
/// `not-found` (the runner's word for "nothing here").
fn spawn_fake(dir: &std::path::Path, replies: HashMap<String, String>) -> FakeRunner {
    let sock = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let reqs: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = reqs.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let replies = replies.clone();
            let sink = sink.clone();
            tokio::spawn(async move {
                let mut line = String::new();
                let mut reader = tokio::io::BufReader::new(stream);
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let parsed: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                let op = parsed["op"].as_str().unwrap_or_default().to_string();
                let reply = replies.get(&op).cloned().unwrap_or_else(|| {
                    "{\"status\":\"err\",\"code\":\"not-found\",\"message\":\"no script\"}"
                        .to_string()
                });
                sink.lock().unwrap().push(parsed);
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    FakeRunner { reqs, socket: sock }
}

/// The fixtures' times are fixed dates, and the daemon forgets a paused or
/// ended terminal after two weeks: its first sweep would race the request.
/// Every time moves by the same amount, so the rows still compare.
fn recent(v: serde_json::Value) -> serde_json::Value {
    static MOVE: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let by = *MOVE.get_or_init(|| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        now - 1_766_500_000
    });
    match v {
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(at) if (1_766_000_000..1_767_000_000).contains(&at) => serde_json::json!(at + by),
            _ => serde_json::Value::Number(n),
        },
        serde_json::Value::Array(a) => a.into_iter().map(recent).collect(),
        serde_json::Value::Object(o) => o.into_iter().map(|(k, v)| (k, recent(v))).collect(),
        other => other,
    }
}

fn runner_doc() -> serde_json::Value {
    recent(
        serde_json::from_str(include_str!("../../../tests/fixtures/runner-pause-v1.json")).unwrap(),
    )
}

fn terms_doc() -> serde_json::Value {
    recent(
        serde_json::from_str(include_str!("../../../tests/fixtures/terms-pause-v1.json")).unwrap(),
    )
}

fn runner_row(name: &str) -> serde_json::Value {
    runner_doc()["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("runner case {name}"))["json"]
        .clone()
}

fn golden(name: &str) -> serde_json::Value {
    terms_doc()["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("golden row {name}"))
        .clone()
}

fn list_reply(rows: &[serde_json::Value]) -> String {
    serde_json::json!({"status": "ok", "data": rows}).to_string()
}

/// Boot the real router; `seed` runs on the daemon's paths BEFORE it starts
/// (the pause ledger is a file the daemon opens lazily).
async fn boot(
    fake: &FakeRunner,
    seed: impl FnOnce(&KbPaths),
) -> (tempfile::TempDir, std::net::SocketAddr) {
    boot_with(fake, seed, None).await
}

async fn boot_with(
    fake: &FakeRunner,
    seed: impl FnOnce(&KbPaths),
    pause: Option<TerminalPauseSection>,
) -> (tempfile::TempDir, std::net::SocketAddr) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
    let terminal = TerminalSection {
        enabled: Some(true),
        runner_socket: Some(fake.socket.clone()),
        pause,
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
    seed(&paths);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr)
}

fn seed_ledger(rows: &[serde_json::Value]) -> impl FnOnce(&KbPaths) + '_ {
    move |paths: &KbPaths| {
        let ledger = TermPauseLedger::open(paths).unwrap();
        for r in rows {
            let mut r = r.clone();
            let o = r.as_object_mut().unwrap();
            o.entry("seq").or_insert(serde_json::json!(0));
            o.entry("at")
                .or_insert_with(|| recent(serde_json::json!(1_766_498_000)));
            let row: Row = serde_json::from_value(r).expect("ledger row");
            ledger.append(row).unwrap();
        }
    }
}

fn get_terms(addr: std::net::SocketAddr) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .get(format!("http://{addr}/api/terms"))
        .header("x-kb-intent", "terminal")
}

fn post(addr: std::net::SocketAddr, path: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("http://{addr}{path}"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
}

/// The row without its number in the order of the list: the daemon gives that when it
/// first sees a terminal, which may be before or after this answer.
fn row_of(body: &serde_json::Value, id: &str) -> Option<serde_json::Value> {
    body["terms"]
        .as_array()?
        .iter()
        .find(|r| r["id"] == id)
        .cloned()
        .map(|mut row| {
            let fields = row.as_object_mut().expect("a row");
            fields.remove("order_id");
            fields.remove("order_since_unix");
            row
        })
}

fn ledger_text(paths_root: &std::path::Path) -> String {
    // The ledger sits under the daemon's state dir inside the tempdir.
    let mut found = String::new();
    for e in walk(paths_root) {
        if e.file_name().is_some_and(|n| n == "ledger.jsonl")
            && e.parent()
                .and_then(|p| p.file_name())
                .is_some_and(|n| n == "term-pauses")
        {
            found.push_str(&std::fs::read_to_string(e).unwrap_or_default());
        }
    }
    found
}

fn walk(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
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

/// A row of the fixture as the list has it, which also says that nobody moved a
/// terminal of its project.
fn listed(row: &serde_json::Value) -> serde_json::Value {
    let mut row = row.clone();
    row["order_fixed"] = false.into();
    row
}

/// THE reload requirement: a page reload is a fresh `GET /api/terms`. A paused
/// terminal the runner still lists (its exit record on the row) and one only
/// the ledger knows (a host reboot wiped the runner) both come back with their
/// reason and a resume object.
#[tokio::test]
async fn a_paused_terminal_survives_a_reload_with_reason_and_resume() {
    let paused = golden("paused_memory_survives_reload");
    let mut replies = HashMap::new();
    replies.insert(
        "list".to_string(),
        list_reply(&[runner_row("list_gone_row_paused")]),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let ledger = paused["ledger"].as_array().unwrap().clone();
    let (_t, addr) = boot(&fake, seed_ledger(&ledger)).await;
    for reload in 0..2 {
        let resp = get_terms(addr).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let body: serde_json::Value = resp.json().await.unwrap();
        let row = row_of(&body, "c0ffee01").unwrap_or_else(|| panic!("reload {reload}: {body}"));
        assert_eq!(row, listed(&paused["row"]), "reload {reload}");
        assert_eq!(row["ended"]["reason"], "paused_memory");
        assert_eq!(row["ended"]["resume"]["available"], true);
    }
}

#[tokio::test]
async fn a_paused_terminal_the_runner_forgot_is_still_listed() {
    let reboot = golden("paused_after_reboot_ledger_only");
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let ledger = reboot["ledger"].as_array().unwrap().clone();
    let (_t, addr) = boot(&fake, seed_ledger(&ledger)).await;
    let body: serde_json::Value = get_terms(addr).send().await.unwrap().json().await.unwrap();
    let row = row_of(&body, "c0ffee01").unwrap_or_else(|| panic!("{body}"));
    assert_eq!(row, listed(&reboot["row"]));
    assert_eq!(
        body["live_count"].as_u64().unwrap_or(0),
        0,
        "a ledger-only row never counts toward the launch cap"
    );
}

/// Nothing holds a paused terminal, so its session gets the name; taken back, the
/// row has no label of before either.
#[tokio::test]
async fn renaming_a_paused_terminal_names_its_session() {
    let reboot = golden("paused_after_reboot_ledger_only");
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let ledger = reboot["ledger"].as_array().unwrap().clone();
    let (_t, addr) = boot(&fake, seed_ledger(&ledger)).await;
    let rename = |body: serde_json::Value| {
        reqwest::Client::new()
            .patch(format!("http://{addr}/api/terms/c0ffee01"))
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal")
            .json(&body)
            .send()
    };
    // Without a word of its session there is nothing to keep a label.
    let only = rename(serde_json::json!({"label": "Shed"})).await.unwrap();
    assert_eq!(only.status().as_u16(), 404);
    for (label, shown) in [
        ("Shed", serde_json::json!("Shed")),
        ("", serde_json::Value::Null),
    ] {
        let body = serde_json::json!({"label": label, "name_session": true});
        let resp = rename(body).await.unwrap();
        assert_eq!(resp.status().as_u16(), 200, "{label:?}");
        let said: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(
            (&said["label"], &said["session_named"]),
            (&shown, &true.into())
        );
        let list: serde_json::Value = get_terms(addr).send().await.unwrap().json().await.unwrap();
        assert_eq!(row_of(&list, "c0ffee01").unwrap()["label"], shown, "{list}");
    }
}

/// The reap clears the ledger, or the row would come straight back; a
/// ledger-only row (the runner answers not-found) is cleared the same way.
#[tokio::test]
async fn removing_an_ended_row_writes_the_ledger_remove_row() {
    let reboot = golden("paused_after_reboot_ledger_only");
    let ledger = reboot["ledger"].as_array().unwrap().clone();
    for path in [
        "/api/terms/c0ffee01/kill",
        "/api/terms/c0ffee01/kill?only=stale",
    ] {
        let mut replies = HashMap::new();
        replies.insert("list".to_string(), list_reply(&[]));
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), replies);
        let (t, addr) = boot(&fake, seed_ledger(&ledger)).await;
        let before: serde_json::Value = get_terms(addr).send().await.unwrap().json().await.unwrap();
        assert!(row_of(&before, "c0ffee01").is_some());
        let resp = post(addr, path).send().await.unwrap();
        // The runner has no such terminal: the ledger's row was all there was.
        assert_eq!(resp.status().as_u16(), 200, "{path}");
        let after: serde_json::Value = get_terms(addr).send().await.unwrap().json().await.unwrap();
        assert!(
            row_of(&after, "c0ffee01").is_none(),
            "the removed row must not come back: {after}"
        );
        let text = ledger_text(t.path());
        assert!(text.contains("\"kind\":\"remove\""), "{text}");
        // Now neither the runner nor the ledger knows the id.
        let again = post(addr, path).send().await.unwrap();
        assert_eq!(again.status().as_u16(), 404, "{path}");
    }
}

/// The input boxes are asked about in ONE runner call that names the ids, and the
/// answer is yes, no or unknown.
#[tokio::test]
async fn typed_asks_the_runner_once_and_answers_without_any_text() {
    let mut replies = HashMap::new();
    replies.insert(
        "memory".to_string(),
        serde_json::json!({"status": "ok", "data": {"terms": [
            {"id": "abcd1234", "tmux": {"composer_empty": false, "pane_command": "claude"}},
            {"id": "c0ffee01", "tmux": {"composer_empty": true}},
        ]}})
        .to_string(),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_t, addr) = boot(&fake, |_| {}).await;
    let resp = reqwest::Client::new()
        .get(format!(
            "http://{addr}/api/terms/typed?ids=abcd1234,c0ffee01,dead01"
        ))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(resp.headers()["cache-control"], "no-store");
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(
        body,
        serde_json::json!({"available": true, "terms": [
            {"id": "abcd1234", "typed": true},
            {"id": "c0ffee01", "typed": false},
            {"id": "dead01", "typed": null},
        ]})
    );
    let asked: Vec<serde_json::Value> = fake
        .reqs
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r["op"] == "memory" && !r["detail_ids"].is_null())
        .map(|r| r["detail_ids"].clone())
        .collect();
    assert_eq!(
        asked,
        [serde_json::json!(["abcd1234", "c0ffee01", "dead01"])]
    );
}

/// `[terminal.pause] notify` reaches the SPA on the memory page.
#[tokio::test]
async fn the_memory_page_carries_the_notify_setting() {
    let mut replies = HashMap::new();
    replies.insert("memory".to_string(), runner_row("memory_reply").to_string());
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    for (set, want) in [(None, true), (Some(false), false)] {
        let pause = TerminalPauseSection {
            notify: set,
            ..Default::default()
        };
        let (_t, addr) = boot_with(&fake, |_| {}, Some(pause)).await;
        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/api/terms/memory"))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["notify"], want, "{set:?}: {body}");
        assert!(body.get("load").is_none(), "this runner reports none");
    }
}

#[tokio::test]
async fn keep_pins_and_unpins_a_terminal() {
    let mut replies = HashMap::new();
    replies.insert(
        "list".to_string(),
        list_reply(&[runner_row("list_live_row_with_memory")]),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_t, addr) = boot(&fake, |_| {}).await;
    let put = reqwest::Client::new()
        .put(format!("http://{addr}/api/terms/abcd1234/keep"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal");
    assert_eq!(put.send().await.unwrap().status().as_u16(), 204);
    let body: serde_json::Value = get_terms(addr).send().await.unwrap().json().await.unwrap();
    assert_eq!(row_of(&body, "abcd1234").unwrap()["keep_running"], true);
    let del = reqwest::Client::new()
        .delete(format!("http://{addr}/api/terms/abcd1234/keep"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal");
    assert_eq!(del.send().await.unwrap().status().as_u16(), 204);
    let body: serde_json::Value = get_terms(addr).send().await.unwrap().json().await.unwrap();
    assert_eq!(row_of(&body, "abcd1234").unwrap()["keep_running"], false);
}

#[tokio::test]
async fn go_on_is_a_switch_of_the_row_and_survives_the_daemon() {
    let mut replies = HashMap::new();
    replies.insert(
        "list".to_string(),
        list_reply(&[runner_row("list_live_row_with_memory")]),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (state, addr) = boot(&fake, |_| {}).await;
    let switch = |method: reqwest::Method, intent: bool| {
        let url = format!("http://{addr}/api/terms/abcd1234/go-on");
        let mut req = reqwest::Client::new()
            .request(method, url)
            .header("Origin", format!("http://{addr}"));
        if intent {
            req = req.header("x-kb-intent", "terminal");
        }
        async move { req.send().await.unwrap().status().as_u16() }
    };
    let row = || async {
        let body: serde_json::Value = get_terms(addr).send().await.unwrap().json().await.unwrap();
        row_of(&body, "abcd1234").unwrap()["go_on"].clone()
    };
    assert_eq!(switch(reqwest::Method::PUT, false).await, 403);
    assert!(row().await.is_null());
    assert_eq!(switch(reqwest::Method::PUT, true).await, 204);
    assert_eq!(row().await, serde_json::json!({"on": true}));
    let kept = walkdir::WalkDir::new(state.path())
        .into_iter()
        .filter_map(Result::ok)
        .find(|e| e.file_name() == "term-go-on.json")
        .expect("the switch is on disk");
    let kept = std::fs::read_to_string(kept.path()).unwrap();
    assert!(kept.contains("abcd1234"), "{kept}");
    assert_eq!(switch(reqwest::Method::DELETE, true).await, 204);
    assert!(row().await.is_null());
}

#[tokio::test]
async fn a_merge_the_operator_waits_for_is_noted_by_the_page_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), HashMap::new());
    let (state, addr) = boot(&fake, |_| {}).await;
    let good = serde_json::json!({"session": "sid-1", "repo": "acme/shop", "number": 7});
    let ask = |body: serde_json::Value| {
        post(addr, "/api/term-pulls/merge")
            .header("content-type", "application/json")
            .body(body.to_string())
    };
    let status = |r: reqwest::Response| r.status().as_u16();
    let bad = serde_json::json!({"session": "sid-1", "repo": "acme", "number": 7});
    assert_eq!(status(ask(bad).send().await.unwrap()), 400);
    let bare = reqwest::Client::new()
        .post(format!("http://{addr}/api/term-pulls/merge"))
        .header("Origin", format!("http://{addr}"))
        .body(good.to_string());
    assert_eq!(status(bare.send().await.unwrap()), 403);
    let files = || {
        walkdir::WalkDir::new(state.path())
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.file_name() == "term-merges.json")
            .count()
    };
    assert_eq!(files(), 0);
    assert_eq!(status(ask(good).send().await.unwrap()), 204);
    assert_eq!(files(), 1);
}

#[tokio::test]
async fn resume_relaunches_under_the_same_id_with_the_recorded_session() {
    let paused = golden("paused_memory_survives_reload");
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    replies.insert("launch".to_string(), runner_row("launch_reply").to_string());
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let ledger = paused["ledger"].as_array().unwrap().clone();
    let (_t, addr) = boot(&fake, seed_ledger(&ledger)).await;
    let resp = post(addr, "/api/terms/c0ffee01/resume")
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(
        body,
        serde_json::json!({"id": "c0ffee01", "already_running": false, "advisory": null})
    );
    let launch = fake
        .reqs
        .lock()
        .unwrap()
        .iter()
        .find(|r| r["op"] == "launch")
        .cloned()
        .expect("the runner saw a launch");
    assert_eq!(launch["id"], "c0ffee01");
    assert_eq!(launch["harness"], "claude");
    assert_eq!(launch["resume_sid"], "11111111-2222-4333-8444-555555555555");
    assert_eq!(launch["cwd"], "/work/other");
}

/// The page that resumes says light or dark, and whether the tool stays on its
/// own theme. One that says nothing, and a runner from before the look, give the
/// request as it was: the runner then takes what it wrote down.
#[tokio::test]
async fn resume_carries_the_look_of_the_page_that_asks() {
    let light = "{\"look\":\"light\"}";
    let own = "{\"look\":\"dark\",\"own_theme\":true}";
    for (capability, body, status, look, own_theme) in [
        ("launch_look", "{}", 200, None, None),
        ("launch_look", light, 200, Some("light"), None),
        ("launch_look", own, 200, Some("dark"), Some(true)),
        ("launch_id", light, 200, None, None),
        ("launch_look", "{\"look\":\"sepia\"}", 400, None, None),
        ("launch_look", "{\"bg\":\"black\"}", 400, None, None),
    ] {
        let paused = golden("paused_memory_survives_reload");
        let mut replies = HashMap::new();
        replies.insert("list".to_string(), list_reply(&[]));
        let pong = serde_json::json!({
            "status": "ok",
            "data": {"pong": true, "capabilities": [capability]},
        });
        replies.insert("ping".to_string(), pong.to_string());
        replies.insert("launch".to_string(), runner_row("launch_reply").to_string());
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake(tmp.path(), replies);
        let ledger = paused["ledger"].as_array().unwrap().clone();
        let (_t, addr) = boot(&fake, seed_ledger(&ledger)).await;
        let resp = post(addr, "/api/terms/c0ffee01/resume")
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), status, "{body}");
        let reqs = fake.reqs.lock().unwrap();
        let launch = reqs.iter().find(|r| r["op"] == "launch");
        assert_eq!(launch.is_some(), status == 200, "{body}");
        if let Some(launch) = launch {
            assert_eq!(
                launch.get("look").and_then(|v| v.as_str()),
                look,
                "{capability} {body}"
            );
            assert_eq!(
                launch.get("own_theme").and_then(|v| v.as_bool()),
                own_theme,
                "{capability} {body}"
            );
        }
    }
}

/// A holder that still answers is not an error: the terminal is running.
#[tokio::test]
async fn resume_is_idempotent_when_the_runner_says_a_holder_answers() {
    let paused = golden("paused_memory_survives_reload");
    let mut replies = HashMap::new();
    let mut live = runner_row("list_live_row_with_memory");
    live["id"] = serde_json::json!("c0ffee01");
    replies.insert("list".to_string(), list_reply(&[live]));
    replies.insert(
        "launch".to_string(),
        runner_row("launch_err_holder_answers").to_string(),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let ledger = paused["ledger"].as_array().unwrap().clone();
    let (_t, addr) = boot(&fake, seed_ledger(&ledger)).await;
    let resp = post(addr, "/api/terms/c0ffee01/resume")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["already_running"], true);
}

#[tokio::test]
async fn resume_refusals_carry_a_machine_reason() {
    let signal = golden("signal_no_sid_not_resumable");
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let ledger = signal["ledger"].as_array().unwrap().clone();
    let (_t, addr) = boot(&fake, seed_ledger(&ledger)).await;
    let resp = post(addr, "/api/terms/5151beef/resume")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let p: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(p["type"], "urn:kb:errors:resume-unavailable");
    assert_eq!(p["reason"], "no_sid");
    // An id nobody knows is a plain 404.
    let resp = post(addr, "/api/terms/00000f0f/resume")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
}

/// Its session was gone on with outside kb: the row says so, and a resume that
/// comes anyway starts no second program on it.
#[tokio::test]
async fn a_session_that_runs_outside_kb_is_not_resumed_from_its_old_terminal() {
    let paused = golden("paused_memory_survives_reload");
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    replies.insert("launch".to_string(), runner_row("launch_reply").to_string());
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let ledger = paused["ledger"].as_array().unwrap().clone();
    let (_t, addr) = boot(&fake, seed_ledger(&ledger)).await;
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", format!("http://{addr}"))
        .json(&serde_json::json!({
            "v": 1,
            "session_id": "11111111-2222-4333-8444-555555555555",
            "harness": "claude",
            "event": "start",
            "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "pid": 78,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let body: serde_json::Value = get_terms(addr).send().await.unwrap().json().await.unwrap();
    let row = row_of(&body, "c0ffee01").expect("the paused row");
    assert_eq!(row["ended"]["resume"]["available"], false);
    assert_eq!(row["ended"]["resume"]["unavailable"], "already_open");
    let resp = post(addr, "/api/terms/c0ffee01/resume")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let p: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(p["reason"], "already_open");
    assert!(!fake
        .reqs
        .lock()
        .unwrap()
        .iter()
        .any(|r| r["op"] == "launch"));
}

/// The same without a beat: kb started after the session was last heard of, and
/// only the runner knows that it still runs.
#[tokio::test]
async fn a_silent_session_that_runs_outside_is_not_resumed_from_its_old_terminal() {
    let paused = golden("paused_memory_survives_reload");
    let holders = serde_json::json!({"status": "ok", "data": {"holders": [{
        "harness": "claude", "session_id": "11111111-2222-4333-8444-555555555555",
        "pid": 7, "started_unix": 1, "place": "outside",
    }]}});
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    replies.insert("launch".to_string(), runner_row("launch_reply").to_string());
    replies.insert("session_holders".to_string(), holders.to_string());
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let ledger = paused["ledger"].as_array().unwrap().clone();
    let (_t, addr) = boot(&fake, seed_ledger(&ledger)).await;
    let body: serde_json::Value = get_terms(addr).send().await.unwrap().json().await.unwrap();
    let row = row_of(&body, "c0ffee01").expect("the paused row");
    assert_eq!(row["ended"]["resume"]["unavailable"], "already_open");
    let resp = post(addr, "/api/terms/c0ffee01/resume")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let p: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(p["type"], "urn:kb:errors:resume-unavailable");
    assert_eq!(p["reason"], "already_open");
    assert_eq!(p["detail"], "It still runs outside kb. End it there first.");
    let reqs = fake.reqs.lock().unwrap();
    assert!(!reqs.iter().any(|r| r["op"] == "launch"));
}

#[tokio::test]
async fn a_missing_working_directory_is_its_own_refusal() {
    let paused = golden("paused_memory_survives_reload");
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    replies.insert(
        "launch".to_string(),
        "{\"status\":\"err\",\"code\":\"bad-request\",\"message\":\"cwd does not exist\"}"
            .to_string(),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let ledger = paused["ledger"].as_array().unwrap().clone();
    let (_t, addr) = boot(&fake, seed_ledger(&ledger)).await;
    let resp = post(addr, "/api/terms/c0ffee01/resume")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let p: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(p["type"], "urn:kb:errors:resume-cwd-missing");
    assert_eq!(p["reason"], "cwd_missing");
}

/// A terminal with no verified session is refused before anything is planned.
#[tokio::test]
async fn pause_refuses_a_terminal_with_no_verified_session() {
    let mut replies = HashMap::new();
    let mut live = runner_row("list_live_row_with_memory");
    live["harness"] = serde_json::json!("omp");
    replies.insert("list".to_string(), list_reply(&[live]));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (t, addr) = boot(&fake, |_| {}).await;
    let resp = post(addr, "/api/terms/abcd1234/pause")
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let p: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(p["type"], "urn:kb:errors:not-pausable");
    assert_eq!(p["reason"], "no_session");
    assert!(
        !ledger_text(t.path()).contains("pause_planned"),
        "nothing is planned for a refused pause"
    );
    // The runner never saw a pause.
    assert!(!fake.reqs.lock().unwrap().iter().any(|r| r["op"] == "pause"));
}

#[tokio::test]
async fn pause_refuses_a_shell_and_an_unknown_terminal_and_a_bad_body() {
    let mut replies = HashMap::new();
    let mut shell = runner_row("list_live_row_with_memory");
    shell["harness"] = serde_json::Value::Null;
    replies.insert("list".to_string(), list_reply(&[shell]));
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let (_t, addr) = boot(&fake, |_| {}).await;
    let resp = post(addr, "/api/terms/abcd1234/pause")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 409);
    let p: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(p["reason"], "shell_terminal");
    let resp = post(addr, "/api/terms/feed9999/pause")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    let resp = post(addr, "/api/terms/abcd1234/pause")
        .header("content-type", "application/json")
        .body("{\"surprise\":true}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    // The terminal gate: no intent header, no entry.
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/terms/abcd1234/pause"))
        .header("Origin", format!("http://{addr}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
}

/// The machine restarted while two terminals ran: the runner knows nothing of
/// them any more, and the note the daemon kept makes them rows that say so and
/// come back under their own id, with the name and the pin they had.
#[tokio::test]
async fn terminals_that_ran_when_the_machine_restarted_can_be_reopened() {
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    replies.insert("launch".to_string(), runner_row("launch_reply").to_string());
    replies.insert(
        "set_meta".to_string(),
        serde_json::json!({"status": "ok", "data": {"label": "tests", "pinned": true}}).to_string(),
    );
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let note = |paths: &KbPaths| {
        std::fs::create_dir_all(&paths.state).unwrap();
        let term = |id: &str, more: serde_json::Value| {
            let mut t = serde_json::json!({
                "id": id, "harness": "omp", "cwd": "/work/proj", "started_unix": 1_766_470_000,
            });
            t.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            t
        };
        std::fs::write(
            paths.term_open_file(),
            serde_json::json!({
                "schema": "kb-term-open/1", "boot": "an-earlier-boot", "at": 1_766_499_000,
                "terms": [
                    term("feed0007", serde_json::json!({
                        "session_id": "sid-7", "label": "tests", "pinned": true,
                    })),
                    term("feed0008", serde_json::json!({})),
                ],
            })
            .to_string(),
        )
        .unwrap();
    };
    let (t, addr) = boot(&fake, note).await;

    let mut body = serde_json::Value::Null;
    for _ in 0..100 {
        body = get_terms(addr).send().await.unwrap().json().await.unwrap();
        if row_of(&body, "feed0008").is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let row = row_of(&body, "feed0007").unwrap_or_else(|| panic!("{body}"));
    assert_eq!(row["ended"]["reason"], "host_restart", "{row}");
    assert_eq!(row["ended"]["by"], "host");
    assert_eq!(row["ended"]["resume"]["available"], true);
    assert_eq!(
        (&row["label"], &row["pinned"]),
        (&"tests".into(), &true.into())
    );
    let row = row_of(&body, "feed0008").unwrap();
    assert_eq!(row["ended"]["resume"]["unavailable"], "no_sid", "{row}");

    // The note is of this boot now, and names nothing: no second report.
    let file = walk(t.path())
        .into_iter()
        .find(|p| p.file_name().is_some_and(|n| n == "term-open.json"))
        .expect("the note is there");
    let mut now = serde_json::Value::Null;
    for _ in 0..100 {
        now = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        if now["boot"] != "an-earlier-boot" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    assert_ne!(now["boot"], "an-earlier-boot");
    assert_eq!(now["terms"], serde_json::json!([]));

    let resp = post(addr, "/api/terms/feed0007/resume")
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let reqs = fake.reqs.lock().unwrap().clone();
    let of = |op: &str| {
        reqs.iter()
            .find(|r| r["op"] == op)
            .unwrap_or_else(|| panic!("no {op} in {reqs:?}"))
    };
    assert_eq!(of("launch")["id"], "feed0007");
    assert_eq!(of("launch")["resume_sid"], "sid-7");
    assert_eq!(of("launch")["cwd"], "/work/proj");
    assert_eq!(of("set_meta")["id"], "feed0007");
    assert_eq!(of("set_meta")["label"], "tests");
    assert_eq!(of("set_meta")["pinned"], true);
}

/// After a restart of the machine the list names a round, the page reads it, and
/// one press opens what is left: a second one starts nothing twice.
#[tokio::test]
async fn one_press_opens_what_a_restart_closed_each_once() {
    let tmp = tempfile::tempdir().unwrap();
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[]));
    // It starts, and the runner's list never has it: its program ended at once.
    replies.insert("launch".to_string(), runner_row("launch_reply").to_string());
    let fake = spawn_fake(tmp.path(), replies);
    let note = |paths: &KbPaths| {
        std::fs::create_dir_all(&paths.state).unwrap();
        let term = |id: &str, sid: &str| {
            serde_json::json!({
                "id": id, "harness": "omp", "cwd": "/work/proj", "session_id": sid,
                "started_unix": 1_766_470_000, "asks": 1_766_498_000,
            })
        };
        let note = serde_json::json!({
            "schema": "kb-term-open/1", "boot": "an-earlier-boot", "at": 1_766_499_000,
            "terms": [term("feed0007", "sid-7"), term("feed0008", "sid-8")],
        });
        std::fs::write(paths.term_open_file(), note.to_string()).unwrap();
    };
    let (_t, addr) = boot(&fake, note).await;

    let read = |path: &'static str| async move {
        let req = reqwest::Client::new().get(format!("http://{addr}/api/terms{path}"));
        let resp = req.header("x-kb-intent", "terminal").send().await.unwrap();
        resp.json::<serde_json::Value>().await.unwrap()
    };
    let mut said = serde_json::Value::Null;
    for _ in 0..100 {
        said = read("/restart").await;
        if said["round"]["rows"][1]["was"].is_string() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    assert!(read("").await["restart_rev"].is_u64(), "the list names it");
    assert_eq!(
        (&said["auto"], &said["alone"]),
        (&false.into(), &false.into())
    );
    let rows = said["round"]["rows"].as_array().unwrap().clone();
    let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["feed0007", "feed0008"]);
    assert_eq!(rows[0]["step"], "closed");
    assert_eq!(rows[0]["was"], "asked", "{said}");
    assert_eq!(read("/restart/feed0007").await["session_id"], "sid-7");
    let launches = || {
        let reqs = fake.reqs.lock().unwrap();
        let of = reqs.iter().filter(|r| r["op"] == "launch");
        of.map(|r| r["id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert!(launches().is_empty(), "looking starts nothing");

    let press = || {
        post(addr, "/api/terms/restart/reopen")
            .header("content-type", "application/json")
            .body("{\"look\":\"light\"}")
            .send()
    };
    let (one, two) = tokio::join!(press(), press());
    assert_eq!(one.unwrap().status().as_u16(), 200);
    assert_eq!(two.unwrap().status().as_u16(), 200);
    let mut said = serde_json::Value::Null;
    for _ in 0..100 {
        said = read("/restart").await;
        let rows = said["round"]["rows"].as_array().unwrap();
        if rows.iter().all(|r| r["step"] == "failed") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    assert_eq!(said["round"]["rows"][1]["step"], "failed", "{said}");
    assert_eq!(launches(), ["feed0007", "feed0008"]);

    let resp = post(addr, "/api/terms/restart/done").send().await.unwrap();
    let said: serde_json::Value = resp.json().await.unwrap();
    assert!(said.get("round").is_none(), "{said}");
    assert!(read("").await["restart_rev"].is_null());
}

/// The kernel killed a terminal, and all its runner has of it is the id and how
/// it ended. What the daemon noted while it ran names its tool, its folder and
/// its session: it comes back like any other.
#[tokio::test]
async fn a_killed_terminal_comes_back_from_what_the_daemon_noted() {
    let mut killed = runner_row("list_gone_row_oom_kill");
    killed["id"] = "feed0009".into();
    for unknown in ["harness", "cwd", "started_unix", "resume_sid"] {
        killed[unknown] = serde_json::Value::Null;
    }
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[killed.clone()]));
    replies.insert(
        "ended".to_string(),
        list_reply(&[serde_json::json!({"id": "feed0009", "ended": killed["ended"]})]),
    );
    replies.insert("launch".to_string(), runner_row("launch_reply").to_string());
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let boot_id = kb_core::terminal_pause::open::Boot::current().unwrap().id;
    let note = |paths: &KbPaths| {
        std::fs::create_dir_all(&paths.state).unwrap();
        let note = serde_json::json!({
            "schema": "kb-term-open/1", "boot": boot_id, "at": 1_766_499_000,
            "terms": [{
                "id": "feed0009", "harness": "omp", "cwd": "/work/proj",
                "session_id": "sid-9", "label": "tests", "pinned": false,
            }],
        });
        std::fs::write(paths.term_open_file(), note.to_string()).unwrap();
    };
    let (_t, addr) = boot(&fake, note).await;

    let mut row = serde_json::Value::Null;
    for _ in 0..100 {
        let body: serde_json::Value = get_terms(addr).send().await.unwrap().json().await.unwrap();
        row = row_of(&body, "feed0009").unwrap();
        if row["ended"]["resume"]["available"] == true {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    assert_eq!(row["ended"]["reason"], "oom_kill", "{row}");
    assert_eq!(row["ended"]["resume"]["available"], true, "{row}");
    assert_eq!(row["ended"]["resume"]["resume_sid"], "sid-9");
    assert_eq!(
        (&row["harness"], &row["label"]),
        (&"omp".into(), &"tests".into())
    );

    let resp = post(addr, "/api/terms/feed0009/resume")
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let reqs = fake.reqs.lock().unwrap().clone();
    let launch = reqs.iter().find(|r| r["op"] == "launch").unwrap();
    assert_eq!(launch["id"], "feed0009");
    assert_eq!(launch["harness"], "omp");
    assert_eq!(launch["resume_sid"], "sid-9");
    assert_eq!(launch["cwd"], "/work/proj");
}

/// Nobody recorded an end of these. Whether one runs is the runner's word alone:
/// the note is no reason to say so, nor a missing record one to say "no such
/// terminal".
#[tokio::test]
async fn a_resume_without_an_end_on_record_goes_by_the_runners_list() {
    let mut live = runner_row("list_live_row_with_memory");
    live["id"] = "feed0001".into();
    let mut replies = HashMap::new();
    replies.insert("list".to_string(), list_reply(&[live]));
    replies.insert("launch".to_string(), runner_row("launch_reply").to_string());
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), replies);
    let boot_id = kb_core::terminal_pause::open::Boot::current().unwrap().id;
    // The ledger's last word on the third is that it came back.
    let resumed = serde_json::json!({"kind": "resume", "term": "feed0003"});
    let (_t, addr) = boot(&fake, |paths: &KbPaths| {
        seed_ledger(&[resumed])(paths);
        let term = |id: &str| {
            serde_json::json!({
                "id": id, "harness": "omp", "cwd": "/work/proj",
                "session_id": format!("sid-{id}"), "pinned": false,
            })
        };
        let terms = ["feed0001", "feed0002", "feed0003"].map(term);
        let note = serde_json::json!({
            "schema": "kb-term-open/1", "boot": boot_id, "at": 1_766_499_000, "terms": terms,
        });
        std::fs::write(paths.term_open_file(), note.to_string()).unwrap();
    })
    .await;
    let mut said = Vec::new();
    for id in ["feed0001", "feed0002", "feed0003"] {
        let resp = post(addr, &format!("/api/terms/{id}/resume"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200, "{id}");
        let body: serde_json::Value = resp.json().await.unwrap();
        said.push(body["already_running"].as_bool().unwrap());
    }
    assert_eq!(said, [true, false, false]);
    let reqs = fake.reqs.lock().unwrap().clone();
    let started: Vec<_> = reqs
        .iter()
        .filter(|r| r["op"] == "launch")
        .map(|r| (r["id"].clone(), r["resume_sid"].clone()))
        .collect();
    let want = |id: &str| {
        (
            serde_json::json!(id),
            serde_json::json!(format!("sid-{id}")),
        )
    };
    assert_eq!(started, [want("feed0002"), want("feed0003")]);
}
