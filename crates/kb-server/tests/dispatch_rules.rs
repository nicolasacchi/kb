//! kbt2 DISP43 -- standing permission rules over the REAL router: the
//! operator's create / list / revoke routes, the rule seam on the hook's
//! `POST /api/dispatch/perm`, and what the ledger and the board say about a
//! decision a rule made. Synthetic sessions and commands only.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, DispatchSection, KbConfig, KbSection, TerminalSection,
    UiSection,
};
use kb_core::dispatch::{
    derive_state, Actor, Consent, DispatchLedger, FromKind, Kind, NewRow, OutcomeState, Row,
    Strength,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(15);
const BEAT_ORIGIN: &str = "http://localhost:4000";
const TOKEN: &str = "test-token-fixture-deadbeef";
const XFF: [(&str, &str); 2] = [
    ("X-Forwarded-For", "203.0.113.9"),
    ("Authorization", "Bearer test-token-fixture-deadbeef"),
];
/// A token shape the secrets floor catches.
const SENTINEL: &str = concat!("ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
const SID: &str = "claude-perm-1";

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

struct Opts {
    dispatch: bool,
    hook: bool,
}

struct Stack {
    _tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
    paths: KbPaths,
}

async fn boot(opts: Opts, seed: impl FnOnce(&KbPaths)) -> Stack {
    boot_with_ask(opts, false, seed).await
}

/// `ask`: also turn DISP41's `[dispatch] ask_hook` on, so both hooks share
/// one daemon and one ledger.
async fn boot_with_ask(opts: Opts, ask: bool, seed: impl FnOnce(&KbPaths)) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!(
        "test-dp-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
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
        terminal: TerminalSection {
            enabled: Some(true),
            ..Default::default()
        },
        dispatch: DispatchSection {
            enabled: Some(opts.dispatch),
            permission_hook: Some(opts.hook),
            ask_hook: Some(ask),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    seed(&paths);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    Stack {
        _tmp: tmp,
        addr,
        paths,
    }
}

async fn on() -> Stack {
    boot(
        Opts {
            dispatch: true,
            hook: true,
        },
        |_| {},
    )
    .await
}
fn ledger_rows(paths: &KbPaths) -> Vec<Row> {
    DispatchLedger::open(paths)
        .unwrap()
        .read_rows()
        .unwrap_or_default()
}

fn state_of(paths: &KbPaths, id: &str) -> String {
    let rows = ledger_rows(paths);
    let seq = rows.iter().find(|r| r.id == id).expect("row").seq;
    derive_state(seq, &rows).expect("derived").as_wire()
}

fn outcomes_of(paths: &KbPaths, id: &str, st: OutcomeState) -> Vec<Row> {
    ledger_rows(paths)
        .into_iter()
        .filter(|r| r.kind == Kind::Outcome && r.of.as_deref() == Some(id) && r.state == Some(st))
        .collect()
}

fn problem_type(v: &Value) -> String {
    v["type"].as_str().unwrap_or_default().to_string()
}

async fn beat(addr: std::net::SocketAddr, sid: &str, event: &str) {
    let body = json!({
        "v": 1, "session_id": sid, "harness": "claude", "event": event,
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": "/work/proj", "pid": 7777, "detail": {},
    });
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", BEAT_ORIGIN)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "{:?}", resp.text().await);
}

async fn send(req: reqwest::RequestBuilder) -> (u16, String) {
    let resp = tokio::time::timeout(DEADLINE, req.send())
        .await
        .expect("deadline")
        .unwrap();
    let status = resp.status().as_u16();
    (status, resp.text().await.unwrap_or_default())
}

fn parsed((st, text): (u16, String)) -> (u16, Value) {
    (st, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn perm(addr: std::net::SocketAddr, sid: &str, cmd: &str) -> (u16, Value) {
    perm_tool(addr, sid, "Bash", json!({"command": cmd})).await
}

async fn perm_tool(
    addr: std::net::SocketAddr,
    sid: &str,
    tool: &str,
    input: Value,
) -> (u16, Value) {
    let body = json!({"session_id": sid, "tool_name": tool, "tool_input": input});
    let req = reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch/perm"))
        .header("Content-Type", "application/json")
        .body(body.to_string());
    parsed(send(req).await)
}

async fn poll(addr: std::net::SocketAddr, id: &str, sid: &str) -> Value {
    let req = reqwest::Client::new().get(format!(
        "http://{addr}/api/dispatch/perm/{id}?session_id={sid}"
    ));
    let (st, v) = parsed(send(req).await);
    assert_eq!(st, 200, "{v}");
    v
}

/// The operator (SPA Origin + intent header) or a plain client.
async fn op_post(
    addr: std::net::SocketAddr,
    path: &str,
    body: Option<&Value>,
    operator: bool,
) -> (u16, Value) {
    let mut req = reqwest::Client::new().post(format!("http://{addr}/api/dispatch/{path}"));
    if operator {
        req = req
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal");
    }
    if let Some(b) = body {
        req = req
            .header("Content-Type", "application/json")
            .body(b.to_string());
    }
    parsed(send(req).await)
}

fn rule(
    scope: (&str, &str),
    tool: &str,
    m: &str,
    effect: &str,
    pattern: &str,
    secs: i64,
    note: Option<&str>,
) -> Value {
    let field = if tool == "Bash" {
        "command"
    } else {
        "file_path"
    };
    let mut v = json!({
        "scope": {"kind": scope.0, "value": scope.1},
        "tool": tool, "arg_field": field, "match": m, "effect": effect,
        "pattern": pattern, "expires_in_secs": secs,
    });
    if let Some(n) = note {
        v["note"] = json!(n);
    }
    v
}

/// A session-scoped Bash rule on `SID`.
fn bash_rule(m: &str, effect: &str, pattern: &str, note: Option<&str>) -> Value {
    rule(("session", SID), "Bash", m, effect, pattern, 3_600, note)
}

async fn create_rule(addr: std::net::SocketAddr, body: &Value) -> (u16, Value) {
    op_post(addr, "rules", Some(body), true).await
}

async fn make_rule(addr: std::net::SocketAddr, body: &Value) -> String {
    let (st, v) = create_rule(addr, body).await;
    assert_eq!(st, 200, "{v}");
    v["id"].as_str().unwrap().to_string()
}

async fn list_rules(addr: std::net::SocketAddr) -> Vec<Value> {
    let req = reqwest::Client::new().get(format!("http://{addr}/api/dispatch/rules"));
    let (st, v) = parsed(send(req).await);
    assert_eq!(st, 200, "{v}");
    v["rules"].as_array().unwrap().clone()
}

async fn get_json(addr: std::net::SocketAddr, path: &str) -> Value {
    let req = reqwest::Client::new().get(format!("http://{addr}{path}"));
    let (st, v) = parsed(send(req).await);
    assert_eq!(st, 200, "{path}: {v}");
    v
}

fn rule_rows(paths: &KbPaths) -> usize {
    ledger_rows(paths)
        .iter()
        .filter(|r| r.kind == Kind::Rule)
        .count()
}

fn decisions(paths: &KbPaths) -> Vec<Row> {
    ledger_rows(paths)
        .into_iter()
        .filter(|r| matches!(r.kind, Kind::Approve | Kind::Deny))
        .collect()
}

fn operator_actor() -> Actor {
    Actor {
        kind: FromKind::Operator,
        id: "operator".into(),
        harness: String::new(),
        strength: Strength::Operator,
    }
}

/// Seed a rule row straight into the ledger (a clock the route would refuse).
fn seed_rule(paths: &KbPaths, def: &Value, at: i64) -> String {
    let l = DispatchLedger::open(paths).unwrap();
    let text = def.to_string();
    let mut n = NewRow::new(at, Kind::Rule, operator_actor());
    n.body_raw = Some(&text);
    n.reason = Some("rule-create".into());
    n.consent = Consent::Free;
    l.append(n).unwrap().id
}

fn on_disk(root: &std::path::Path, needle: &str) -> Vec<String> {
    fn walk(dir: &std::path::Path, needle: &[u8], hits: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                walk(&p, needle, hits);
            } else if let Ok(b) = std::fs::read(&p) {
                if b.windows(needle.len()).any(|w| w == needle) {
                    hits.push(p.display().to_string());
                }
            }
        }
    }
    let mut hits = Vec::new();
    walk(root, needle.as_bytes(), &mut hits);
    hits
}

// ------------------------------------------------------------ tests

#[tokio::test]
async fn the_rule_routes_are_a_bodiless_404_unless_both_switches_are_on() {
    for (dispatch, hook) in [(true, false), (false, true), (false, false)] {
        let s = boot(Opts { dispatch, hook }, |_| {}).await;
        let (st, text) =
            send(reqwest::Client::new().get(format!("http://{}/api/dispatch/rules", s.addr))).await;
        assert_eq!((st, text.as_str()), (404, ""), "list {dispatch}/{hook}");
        let (st, v) = create_rule(s.addr, &bash_rule("exact", "allow", "ls", None)).await;
        assert_eq!(st, 404, "create {dispatch}/{hook}: {v}");
        let (st, _) = op_post(s.addr, "rules/d-1/revoke", None, true).await;
        assert_eq!(st, 404, "revoke {dispatch}/{hook}");
        assert_eq!(rule_rows(&s.paths), 0);
    }
}

#[tokio::test]
async fn create_list_revoke_round_trip_with_remaining_time_and_state() {
    let s = on().await;
    assert!(list_rules(s.addr).await.is_empty());
    let id = make_rule(
        s.addr,
        &bash_rule("prefix", "allow", "npm test", Some("the suite")),
    )
    .await;
    assert_eq!(id, "d-1", "the rule id is the create row's id");
    let rows = ledger_rows(&s.paths);
    assert_eq!(rows[0].kind, Kind::Rule);
    assert_eq!(rows[0].from.kind, FromKind::Operator);
    assert_eq!(rows[0].from.strength, Strength::Operator);
    assert_eq!(rows[0].consent, Consent::Free);
    assert_eq!(rows[0].reason.as_deref(), Some("rule-create"));
    let l = list_rules(s.addr).await;
    assert_eq!(l.len(), 1);
    let r = &l[0];
    assert_eq!(r["id"], id);
    assert_eq!(r["state"], "active");
    assert_eq!(r["match"], "prefix");
    assert_eq!(r["effect"], "allow");
    assert_eq!(r["tool"], "Bash");
    assert_eq!(r["arg_field"], "command");
    assert_eq!(r["scope"], json!({"kind": "session", "value": SID}));
    assert_eq!(r["pattern"], "npm test");
    assert_eq!(r["note"], "the suite");
    assert_eq!(r["use_count"], 0);
    let left = r["remaining_secs"].as_i64().unwrap();
    assert!((3_590..=3_600).contains(&left), "{left}");
    // Revoke: listed as revoked with no time left; a second revoke writes nothing.
    let (st, v) = op_post(s.addr, &format!("rules/{id}/revoke"), None, true).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["ids"].as_array().unwrap().len(), 1);
    let l = list_rules(s.addr).await;
    assert_eq!(l[0]["state"], "revoked");
    assert_eq!(l[0]["remaining_secs"], 0);
    let n = ledger_rows(&s.paths).len();
    let (st, v) = op_post(s.addr, &format!("rules/{id}/revoke"), None, true).await;
    assert_eq!((st, v["ids"].as_array().unwrap().len()), (200, 0));
    assert_eq!(ledger_rows(&s.paths).len(), n, "an idempotent revoke");
    let (st, v) = op_post(s.addr, "rules/d-99/revoke", None, true).await;
    assert_eq!(st, 404, "{v}");
}

#[tokio::test]
async fn the_ttl_is_at_most_24_hours_and_a_refusal_appends_nothing() {
    let s = on().await;
    let at = |secs: i64| rule(("session", SID), "Bash", "exact", "allow", "ls", secs, None);
    let (st, v) = create_rule(s.addr, &at(86_401)).await;
    assert_eq!(st, 400, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rule-ttl");
    for secs in [0, -60] {
        let (st, v) = create_rule(s.addr, &at(secs)).await;
        assert_eq!(st, 400, "{v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:rule-ttl");
    }
    let mut missing = at(60);
    missing.as_object_mut().unwrap().remove("expires_in_secs");
    let (st, v) = create_rule(s.addr, &missing).await;
    assert_eq!(st, 400, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rule-ttl");
    assert_eq!(rule_rows(&s.paths), 0, "nothing appended by a refusal");
    let (st, v) = create_rule(s.addr, &at(86_400)).await;
    assert_eq!(st, 200, "exactly 24 h is accepted: {v}");
    let now = chrono::Utc::now().timestamp();
    let exp = v["expires_at"].as_i64().unwrap();
    assert!((exp - now - 86_400).abs() <= 5, "{exp} vs {now}");
}

#[tokio::test]
async fn a_secret_shaped_pattern_or_note_is_refused_and_never_echoed_or_stored() {
    let s = on().await;
    let (st, text) = send(
        reqwest::Client::new()
            .post(format!("http://{}/api/dispatch/rules", s.addr))
            .header("Origin", format!("http://{}", s.addr))
            .header("x-kb-intent", "terminal")
            .header("Content-Type", "application/json")
            .body(bash_rule("exact", "allow", &format!("echo {SENTINEL}"), None).to_string()),
    )
    .await;
    assert_eq!(st, 400, "{text}");
    assert!(text.contains("rule-secret"), "{text}");
    assert!(!text.contains("ghp_"), "never echoed: {text}");
    let (st, v) = create_rule(
        s.addr,
        &bash_rule("exact", "allow", "ls", Some(&format!("because {SENTINEL}"))),
    )
    .await;
    assert_eq!(st, 400, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rule-secret");
    assert_eq!(rule_rows(&s.paths), 0);
    assert!(on_disk(s._tmp.path(), "ghp_").is_empty());
}

#[tokio::test]
async fn glob_unsafe_prefixes_and_bad_shapes_are_refused_before_anything_is_written() {
    let s = on().await;
    for (body, why) in [
        (bash_rule("glob", "allow", "npm *", None), "glob"),
        (bash_rule("prefix", "allow", "a && b", None), "metachar"),
        (bash_rule("prefix", "allow", "a; b", None), "semicolon"),
        (bash_rule("exact", "allow", "", None), "empty pattern"),
        (
            rule(("session", SID), "Write", "prefix", "allow", "/", 60, None),
            "root prefix",
        ),
        (
            rule(
                ("session", SID),
                "Write",
                "prefix",
                "allow",
                "/a/../b",
                60,
                None,
            ),
            "dotdot prefix",
        ),
        (
            rule(
                ("session", SID),
                "mcp__x__go",
                "exact",
                "allow",
                "x",
                60,
                None,
            ),
            "unlisted tool",
        ),
        (
            rule(("galaxy", "x"), "Bash", "exact", "allow", "ls", 60, None),
            "scope kind",
        ),
        (
            rule(
                ("session", "has space"),
                "Bash",
                "exact",
                "allow",
                "ls",
                60,
                None,
            ),
            "scope value",
        ),
    ] {
        let (st, v) = create_rule(s.addr, &body).await;
        assert_eq!(st, 400, "{why}: {v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:rule-invalid", "{why}");
    }
    let mut wrong_field = bash_rule("exact", "allow", "ls", None);
    wrong_field["arg_field"] = json!("file_path");
    assert_eq!(create_rule(s.addr, &wrong_field).await.0, 400);
    let mut extra = bash_rule("exact", "allow", "ls", None);
    extra["glob"] = json!(true);
    assert_eq!(create_rule(s.addr, &extra).await.0, 400);
    assert_eq!(rule_rows(&s.paths), 0);
}

#[tokio::test]
async fn at_most_fifty_rules_are_active_at_once() {
    let s = on().await;
    for i in 0..50 {
        make_rule(
            s.addr,
            &bash_rule("exact", "allow", &format!("echo {i}"), None),
        )
        .await;
    }
    let (st, v) = create_rule(s.addr, &bash_rule("exact", "allow", "echo 50", None)).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rule-limit");
    // A revoke frees a slot.
    assert_eq!(op_post(s.addr, "rules/d-1/revoke", None, true).await.0, 200);
    assert_eq!(
        create_rule(s.addr, &bash_rule("exact", "allow", "echo 50", None))
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn an_identical_active_rule_is_refused_naming_the_first() {
    let s = on().await;
    let first = make_rule(s.addr, &bash_rule("exact", "allow", "echo x", None)).await;
    let rows = rule_rows(&s.paths);
    let (st, v) = create_rule(s.addr, &bash_rule("exact", "allow", "echo x", None)).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rule-duplicate");
    assert!(v["detail"].as_str().unwrap().contains(&first), "{v}");
    assert_eq!(rule_rows(&s.paths), rows, "nothing appended");
    // A different effect, scope or pattern is a different rule.
    let mut deny = bash_rule("exact", "deny", "echo x", None);
    assert_eq!(create_rule(s.addr, &deny).await.0, 200);
    deny = rule(
        ("harness", "claude"),
        "Bash",
        "exact",
        "allow",
        "echo x",
        3_600,
        None,
    );
    assert_eq!(create_rule(s.addr, &deny).await.0, 200);
    // Only the note and the lifetime differ: still a duplicate.
    let mut again = bash_rule("exact", "allow", "echo x", Some("later"));
    again["expires_in_secs"] = json!(7_200);
    let (st, v) = create_rule(s.addr, &again).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rule-duplicate");
    // A revoked twin no longer blocks.
    assert_eq!(
        op_post(s.addr, &format!("rules/{first}/revoke"), None, true)
            .await
            .0,
        200
    );
    assert_eq!(
        create_rule(s.addr, &bash_rule("exact", "allow", "echo x", None))
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn two_concurrent_identical_creates_yield_one_rule() {
    let s = on().await;
    let body = bash_rule("exact", "allow", "echo race", None);
    let (a, b) = tokio::join!(create_rule(s.addr, &body), create_rule(s.addr, &body));
    let mut codes = [a.0, b.0];
    codes.sort_unstable();
    assert_eq!(codes, [200, 409], "{a:?} {b:?}");
    assert_eq!(rule_rows(&s.paths), 1);
}

#[tokio::test]
async fn an_allow_rule_answers_at_once_and_the_ledger_names_the_rule() {
    let s = on().await;
    let rid = make_rule(
        s.addr,
        &bash_rule("exact", "allow", "touch /tmp/kbperm-a", None),
    )
    .await;
    let (st, v) = perm(s.addr, SID, "touch /tmp/kbperm-a").await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(v["state"], "allow");
    assert_eq!(v["rule_id"], rid);
    let id = v["id"].as_str().unwrap().to_string();
    // The permission row, then ONE approve row naming the rule.
    let rows = ledger_rows(&s.paths);
    let permrow = rows.iter().find(|r| r.id == id).unwrap();
    assert_eq!(permrow.reason.as_deref(), Some("permission"));
    assert_eq!(permrow.consent, Consent::Operator);
    assert_eq!(permrow.from.kind, FromKind::Session);
    let ds = decisions(&s.paths);
    assert_eq!(ds.len(), 1);
    assert_eq!(ds[0].kind, Kind::Approve);
    assert_eq!(ds[0].of.as_deref(), Some(id.as_str()));
    assert_eq!(ds[0].rule_id.as_deref(), Some(rid.as_str()));
    assert_eq!(ds[0].reason.as_deref(), Some("rule"));
    assert_eq!(state_of(&s.paths, &id), "queued", "no card: never pending");
    assert_eq!(
        ledger_rows(&s.paths).iter().filter(|r| r.id == id).count(),
        1
    );
    // The hook's FIRST poll gets the answer; the delivered row lands once.
    assert_eq!(poll(s.addr, &id, SID).await, json!({"state": "allow"}));
    assert_eq!(poll(s.addr, &id, SID).await["state"], "allow");
    assert_eq!(state_of(&s.paths, &id), "delivered");
    assert_eq!(outcomes_of(&s.paths, &id, OutcomeState::Delivered).len(), 1);
    // No act ever waited for the operator.
    let pending = get_json(s.addr, "/api/dispatch?state=pending-operator").await;
    assert!(pending["items"].as_array().unwrap().is_empty(), "{pending}");
    // The board: the act names the rule, the thread reads "allowed by rule".
    let show = get_json(s.addr, &format!("/api/dispatch/{id}")).await;
    assert_eq!(
        show["decided_by_rule"],
        json!({"rule_id": rid, "decision": "allow"})
    );
    let thread = show["thread"].as_array().unwrap();
    assert!(
        thread.iter().any(|t| t["text"]
            .as_str()
            .unwrap()
            .contains(&format!("allowed by rule {rid}"))),
        "{show}"
    );
    let l = list_rules(s.addr).await;
    assert_eq!(l[0]["use_count"], 1);
    // A different command is not covered.
    let (st, v) = perm(s.addr, SID, "touch /tmp/kbperm-b").await;
    assert_eq!((st, v["state"].as_str()), (202, Some("pending-operator")));
    assert!(v.get("rule_id").is_none());
}

#[tokio::test]
async fn a_deny_rule_answers_with_its_note_and_no_card_is_queued() {
    let s = on().await;
    let rid = make_rule(
        s.addr,
        &bash_rule("prefix", "deny", "rm ", Some("never delete from here")),
    )
    .await;
    let (st, v) = perm(s.addr, SID, "rm -rf build").await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(
        (v["state"].as_str(), v["rule_id"].as_str()),
        (Some("deny"), Some(rid.as_str()))
    );
    let id = v["id"].as_str().unwrap();
    assert_eq!(
        poll(s.addr, id, SID).await,
        json!({"state": "deny", "message": "never delete from here"})
    );
    let ds = decisions(&s.paths);
    assert_eq!(ds.len(), 1);
    assert_eq!(ds[0].kind, Kind::Deny);
    assert_eq!(ds[0].rule_id.as_deref(), Some(rid.as_str()));
    assert!(state_of(&s.paths, id).starts_with("refused"));
    let show = get_json(s.addr, &format!("/api/dispatch/{id}")).await;
    assert_eq!(
        show["decided_by_rule"],
        json!({"rule_id": rid, "decision": "deny"})
    );
    assert!(
        show["thread"].as_array().unwrap().iter().any(|t| t["text"]
            .as_str()
            .unwrap()
            .contains(&format!("denied by rule {rid}"))),
        "{show}"
    );
    // The note is never on disk as a second copy outside the ledger line.
    let pending = get_json(s.addr, "/api/dispatch?state=pending-operator").await;
    assert!(pending["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn deny_rules_win_over_allow_rules_whatever_their_order() {
    let s = on().await;
    make_rule(s.addr, &bash_rule("prefix", "allow", "git push", None)).await;
    let deny = make_rule(
        s.addr,
        &bash_rule("exact", "deny", "git push --force", Some("no force")),
    )
    .await;
    make_rule(
        s.addr,
        &bash_rule("exact", "allow", "git push --force", None),
    )
    .await;
    let (_, v) = perm(s.addr, SID, "git push --force").await;
    assert_eq!(v["state"], "deny");
    assert_eq!(v["rule_id"], deny);
    let (_, v) = perm(s.addr, SID, "git push origin main").await;
    assert_eq!(v["state"], "allow");
}

#[tokio::test]
async fn a_shell_metacharacter_in_the_remainder_sends_the_request_to_the_operator() {
    let s = on().await;
    // Harness-scoped, and a fresh session per request: the per-session rate
    // cap (a few requests a minute) is not what this test is about.
    make_rule(
        s.addr,
        &rule(
            ("harness", "claude"),
            "Bash",
            "prefix",
            "allow",
            "touch /tmp/kbperm-a",
            3_600,
            None,
        ),
    )
    .await;
    let cmds = [
        "touch /tmp/kbperm-a && echo x",
        "touch /tmp/kbperm-a; echo x",
        "touch /tmp/kbperm-a | tee x",
        "touch /tmp/kbperm-a $(id)",
        "touch /tmp/kbperm-a\necho x",
        "touch /tmp/kbperm-a > /etc/x",
        "touch /tmp/kbperm-ab",
    ];
    for (i, cmd) in cmds.iter().enumerate() {
        let (st, v) = perm(s.addr, &format!("claude-m-{i}"), cmd).await;
        assert_eq!(st, 202, "{cmd:?}: {v}");
        assert_eq!(v["state"], "pending-operator", "{cmd:?}");
    }
    let (_, v) = perm(s.addr, "claude-m-ok", "touch /tmp/kbperm-a -v").await;
    assert_eq!(v["state"], "allow");
    assert_eq!(decisions(&s.paths).len(), 1);
}

#[tokio::test]
async fn file_path_rules_match_on_component_boundaries_and_never_across_dotdot() {
    let s = on().await;
    make_rule(
        s.addr,
        &rule(
            ("session", SID),
            "Write",
            "prefix",
            "allow",
            "/work/proj/src",
            3_600,
            None,
        ),
    )
    .await;
    let w = |p: &str| json!({"file_path": p, "content": "x"});
    let (_, v) = perm_tool(s.addr, SID, "Write", w("/work/proj/src/a.rs")).await;
    assert_eq!(v["state"], "allow");
    for p in [
        "/work/proj/srcx/a.rs",
        "/work/proj/src/../secrets",
        "/work/proj/other",
    ] {
        let (_, v) = perm_tool(s.addr, SID, "Write", w(p)).await;
        assert_eq!(v["state"], "pending-operator", "{p}");
    }
    // A rule for Write never answers an Edit.
    let (_, v) = perm_tool(s.addr, SID, "Edit", w("/work/proj/src/a.rs")).await;
    assert_eq!(v["state"], "pending-operator");
}

/// A rule on the file key of one harness never answers a call that names a
/// second place, in either spelling and in omp's patch-in-`input` edits.
#[tokio::test]
async fn a_file_call_that_names_two_places_is_answered_by_no_rule() {
    let s = on().await;
    for tool in ["Write", "Edit"] {
        make_rule(
            s.addr,
            &rule(
                ("harness", "claude"),
                tool,
                "prefix",
                "allow",
                "/proj",
                3_600,
                None,
            ),
        )
        .await;
    }
    let decoys = [
        ("write", json!({"file_path": "/proj/ok", "path": "/srv/x"})),
        ("Write", json!({"file_path": "/proj/ok", "path": "/srv/x"})),
        ("write", json!({"file_path": "/proj/ok"})),
        (
            "edit",
            json!({"path": "/proj/ok", "input": "*** Update File: /srv/x"}),
        ),
    ];
    for (i, (tool, input)) in decoys.into_iter().enumerate() {
        let (st, v) = perm_tool(s.addr, &format!("claude-two-{i}"), tool, input).await;
        assert_eq!(st, 202, "{v}");
        assert_eq!(v["state"], "pending-operator", "{i} {tool}: {v}");
    }
    // The controls: one place, under the key the harness reads.
    for (i, (tool, input)) in [
        ("write", json!({"path": "/proj/ok", "content": "x"})),
        ("Write", json!({"file_path": "/proj/ok", "content": "x"})),
        ("edit", json!({"path": "/proj/ok", "edits": []})),
    ]
    .into_iter()
    .enumerate()
    {
        let (_, v) = perm_tool(s.addr, &format!("claude-one-{i}"), tool, input).await;
        assert_eq!(v["state"], "allow", "{i} {tool}: {v}");
    }
}

#[tokio::test]
async fn an_invisible_character_keeps_an_allow_rule_from_answering() {
    let s = on().await;
    make_rule(s.addr, &bash_rule("prefix", "allow", "npm test", None)).await;
    make_rule(s.addr, &bash_rule("prefix", "deny", "npm publish", None)).await;
    let (_, v) = perm(s.addr, SID, "npm test --silent").await;
    assert_eq!(v["state"], "allow", "{v}");
    let (_, v) = perm(s.addr, SID, "npm test \u{202e}tnelis--").await;
    assert_eq!(v["state"], "pending-operator", "{v}");
    let (_, v) = perm(s.addr, SID, "npm publish \u{202e}tnelis--").await;
    assert_eq!(v["state"], "deny", "{v}");
}

#[tokio::test]
async fn a_revoked_rule_stops_answering_on_the_very_next_request() {
    let s = on().await;
    let rid = make_rule(s.addr, &bash_rule("prefix", "allow", "ls", None)).await;
    let (_, v) = perm(s.addr, SID, "ls -la").await;
    assert_eq!(v["state"], "allow");
    let (st, _) = op_post(s.addr, &format!("rules/{rid}/revoke"), None, true).await;
    assert_eq!(st, 200);
    let (_, v) = perm(s.addr, SID, "ls -la").await;
    assert_eq!(v["state"], "pending-operator", "queued for the human again");
    assert!(v.get("rule_id").is_none());
}

#[tokio::test]
async fn an_expired_rule_never_answers() {
    let s = boot(
        Opts {
            dispatch: true,
            hook: true,
        },
        |_| {},
    )
    .await;
    let now = chrono::Utc::now().timestamp();
    let def = |exp: i64| {
        json!({
            "scope": {"kind": "session", "value": SID}, "tool": "Bash",
            "arg_field": "command", "match": "exact", "effect": "allow",
            "pattern": "echo expired", "expires_at": exp, "note": ""
        })
    };
    seed_rule(&s.paths, &def(now - 1), now - 100);
    let (_, v) = perm(s.addr, SID, "echo expired").await;
    assert_eq!(v["state"], "pending-operator");
    assert_eq!(list_rules(s.addr).await[0]["state"], "expired");
    // The same row with time left answers.
    seed_rule(&s.paths, &def(now + 600), now);
    let (_, v) = perm(s.addr, SID, "echo expired").await;
    assert_eq!(v["state"], "allow");
}

#[tokio::test]
async fn a_request_whose_argument_was_cut_by_the_caps_is_never_matched() {
    let s = on().await;
    make_rule(s.addr, &bash_rule("prefix", "allow", "echo ", None)).await;
    let (_, v) = perm(s.addr, SID, &format!("echo {}", "a".repeat(2_100))).await;
    assert_eq!(v["state"], "pending-operator", "over the 2000-byte cap");
    let (_, v) = perm(s.addr, SID, &format!("echo {}", "a".repeat(1_900))).await;
    assert_eq!(v["state"], "allow", "under the cap it matches");
    // A tool with no direct argument field is never matched either.
    make_rule(
        s.addr,
        &rule(
            ("session", SID),
            "Write",
            "exact",
            "allow",
            "/a",
            3_600,
            None,
        ),
    )
    .await;
    let (_, v) = perm_tool(s.addr, SID, "Write", json!({"content": "x"})).await;
    assert_eq!(v["state"], "pending-operator");
}

#[tokio::test]
async fn matching_runs_on_the_raw_argument_never_the_scrubbed_text() {
    let s = on().await;
    // A prefix rule covers a command whose remainder holds a secret...
    make_rule(s.addr, &bash_rule("prefix", "allow", "echo ", None)).await;
    let cmd = format!("echo {SENTINEL}");
    let (_, v) = perm(s.addr, SID, &cmd).await;
    assert_eq!(v["state"], "allow");
    let id = v["id"].as_str().unwrap().to_string();
    // ...and the ledger holds the scrubbed text only.
    let rows = ledger_rows(&s.paths);
    let stored = rows.iter().find(|r| r.id == id).unwrap();
    let scrubbed = stored.answers.as_ref().unwrap().args_scrubbed.clone();
    assert!(!scrubbed.contains("ghp_"), "{scrubbed}");
    assert_ne!(scrubbed, cmd);
    assert!(on_disk(s._tmp.path(), "ghp_").is_empty());
    // An EXACT rule written from the scrubbed text is a different string: it
    // never matches the raw command.
    let s2 = on().await;
    let (_, first) = perm(s2.addr, SID, &cmd).await;
    let first_id = first["id"].as_str().unwrap().to_string();
    let scrubbed2 = ledger_rows(&s2.paths)
        .into_iter()
        .find(|r| r.id == first_id)
        .unwrap()
        .answers
        .unwrap()
        .args_scrubbed;
    make_rule(s2.addr, &bash_rule("exact", "allow", &scrubbed2, None)).await;
    let (_, v) = perm(s2.addr, SID, &cmd).await;
    assert_eq!(
        v["state"], "pending-operator",
        "scrubbed text is not the raw"
    );
    // And the stored pattern of a created rule is never a secret.
    let (st, v) = create_rule(s2.addr, &bash_rule("exact", "allow", &cmd, None)).await;
    assert_eq!(st, 400, "{v}");
}

#[tokio::test]
async fn project_and_harness_scopes_use_the_registry_view() {
    let s = on().await;
    beat(s.addr, SID, "start").await;
    make_rule(
        s.addr,
        &rule(
            ("project", "proj"),
            "Bash",
            "exact",
            "allow",
            "echo proj",
            3_600,
            None,
        ),
    )
    .await;
    make_rule(
        s.addr,
        &rule(
            ("harness", "claude"),
            "Bash",
            "exact",
            "allow",
            "echo harness",
            3_600,
            None,
        ),
    )
    .await;
    make_rule(
        s.addr,
        &rule(
            ("project", "other"),
            "Bash",
            "exact",
            "allow",
            "echo elsewhere",
            3_600,
            None,
        ),
    )
    .await;
    assert_eq!(perm(s.addr, SID, "echo proj").await.1["state"], "allow");
    assert_eq!(perm(s.addr, SID, "echo harness").await.1["state"], "allow");
    assert_eq!(
        perm(s.addr, SID, "echo elsewhere").await.1["state"],
        "pending-operator"
    );
    // A session the registry does not know has no project: a project rule
    // never matches it, while a session rule on its own id does.
    assert_eq!(
        perm(s.addr, "claude-perm-2", "echo proj").await.1["state"],
        "pending-operator"
    );
}

#[tokio::test]
async fn pause_and_hands_off_come_before_any_rule() {
    let s = on().await;
    make_rule(s.addr, &bash_rule("prefix", "allow", "echo ", None)).await;
    make_rule(
        s.addr,
        &rule(
            ("session", "claude-perm-9"),
            "Bash",
            "prefix",
            "allow",
            "echo ",
            3_600,
            None,
        ),
    )
    .await;
    assert_eq!(perm(s.addr, SID, "echo a").await.1["state"], "allow");
    let before = ledger_rows(&s.paths).len();
    assert_eq!(op_post(s.addr, "pause", None, true).await.0, 200);
    let after_pause = ledger_rows(&s.paths).len();
    let (st, v) = perm(s.addr, SID, "echo b").await;
    assert_eq!(st, 503, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:dispatch-paused");
    assert_eq!(
        ledger_rows(&s.paths).len(),
        after_pause,
        "no row, no rule use"
    );
    assert!(after_pause > before);
    assert_eq!(op_post(s.addr, "resume", None, true).await.0, 200);
    let (st, _) = op_post(
        s.addr,
        "hands-off",
        Some(&json!({"session_id": "claude-perm-9", "on": true})),
        true,
    )
    .await;
    assert_eq!(st, 200);
    let n = ledger_rows(&s.paths).len();
    let (st, v) = perm(s.addr, "claude-perm-9", "echo c").await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:hands-off");
    assert_eq!(ledger_rows(&s.paths).len(), n);
    assert_eq!(
        decisions(&s.paths).len(),
        1,
        "only the first request was ever decided by a rule"
    );
}

#[tokio::test]
async fn only_the_operator_through_the_gate_may_create_or_revoke_a_rule() {
    let s = boot(
        Opts {
            dispatch: true,
            hook: true,
        },
        |paths| {
            std::fs::create_dir_all(&paths.config).unwrap();
            std::fs::write(paths.token_file(), TOKEN).unwrap();
        },
    )
    .await;
    let body = bash_rule("exact", "allow", "ls", None);
    // No Origin, no intent header: refused even from loopback (an agent).
    let (st, _) = op_post(s.addr, "rules", Some(&body), false).await;
    assert_eq!(st, 403);
    // A claimed agent session names itself in the body: still the same gate.
    let req = reqwest::Client::new()
        .post(format!("http://{}/api/dispatch/rules", s.addr))
        .header("Content-Type", "application/json")
        .header("X-Kb-Session", SID)
        .body(body.to_string());
    assert_eq!(send(req).await.0, 403);
    // A token caller is refused too, even with the SPA headers.
    let token_post = |path: &str, b: Option<&Value>| {
        let mut req = reqwest::Client::new()
            .post(format!("http://{}/api/dispatch/{path}", s.addr))
            .header("Authorization", format!("Bearer {TOKEN}"))
            .header("Origin", format!("http://{}", s.addr))
            .header("x-kb-intent", "terminal");
        if let Some(b) = b {
            req = req
                .header("Content-Type", "application/json")
                .body(b.to_string());
        }
        req
    };
    assert_eq!(send(token_post("rules", Some(&body))).await.0, 403);
    assert_eq!(rule_rows(&s.paths), 0, "nothing was written");
    let id = make_rule(s.addr, &body).await;
    assert_eq!(
        op_post(s.addr, &format!("rules/{id}/revoke"), None, false)
            .await
            .0,
        403
    );
    assert_eq!(
        send(token_post(&format!("rules/{id}/revoke"), None))
            .await
            .0,
        403
    );
    assert_eq!(list_rules(s.addr).await[0]["state"], "active");
    assert_eq!(rule_rows(&s.paths), 1, "no revoke row either");
    // The list is a plain bearer read: a token caller from off-box reads it.
    let mut req = reqwest::Client::new().get(format!("http://{}/api/dispatch/rules", s.addr));
    for (k, v) in XFF {
        req = req.header(k, v);
    }
    let (st, text) = send(req).await;
    assert_eq!(st, 200, "{text}");
}

#[tokio::test]
async fn an_agent_proposal_never_becomes_a_rule_and_the_agent_cannot_use_permit_to_make_one() {
    let s = on().await;
    let (_, v) = perm(s.addr, SID, "echo waiting").await;
    let id = v["id"].as_str().unwrap();
    let (st, _) = op_post(
        s.addr,
        &format!("{id}/permit"),
        Some(&json!({"decision": "allow", "session_id": "agent-boss"})),
        false,
    )
    .await;
    assert_eq!(st, 202);
    assert_eq!(rule_rows(&s.paths), 0);
    // The same command still waits for the human.
    let (_, v) = perm(s.addr, SID, "echo waiting").await;
    assert_eq!(v["state"], "pending-operator");
}

#[tokio::test]
async fn a_rule_row_is_not_an_act_that_can_be_delivered_or_waits_for_a_tap() {
    let s = on().await;
    let rid = make_rule(s.addr, &bash_rule("exact", "allow", "ls", None)).await;
    let (st, v) = op_post(s.addr, &format!("rules/{rid}/revoke"), None, true).await;
    assert_eq!(st, 200, "{v}");
    let pending = get_json(s.addr, "/api/dispatch?state=pending-operator").await;
    assert!(pending["items"].as_array().unwrap().is_empty());
    // Both rows are listed as `rule` acts (the board filters them out of its
    // rows), never as anything the delivery service acts on.
    let all = get_json(s.addr, "/api/dispatch?kind=rule").await;
    assert_eq!(all["items"].as_array().unwrap().len(), 2);
    assert_eq!(state_of(&s.paths, &rid), "queued");
    assert!(outcomes_of(&s.paths, &rid, OutcomeState::Delivered).is_empty());
}

#[tokio::test]
async fn a_rule_note_never_leaves_scrubbed_text_on_the_list_or_the_board() {
    let s = on().await;
    let now = chrono::Utc::now().timestamp();
    // A hand-seeded row (the ledger scrubs the body on append): the list
    // carries no token whatever.
    seed_rule(
        &s.paths,
        &json!({
            "scope": {"kind": "session", "value": SID}, "tool": "Bash",
            "arg_field": "command", "match": "exact", "effect": "allow",
            "pattern": "ls", "expires_at": now + 600,
            "note": format!("kept {SENTINEL}")
        }),
        now,
    );
    let (_, text) =
        send(reqwest::Client::new().get(format!("http://{}/api/dispatch/rules", s.addr))).await;
    assert!(!text.contains("ghp_"), "{text}");
    let (_, text) =
        send(reqwest::Client::new().get(format!("http://{}/api/dispatch?kind=rule", s.addr))).await;
    assert!(!text.contains("ghp_"), "{text}");
}

/// DISPFIX3: an ALLOW rule never answers a Bash call that asks to run
/// outside the sandbox; the same command without the flag is allowed, and a
/// DENY rule still applies to the flagged call.
#[tokio::test]
async fn an_allow_rule_never_answers_a_sandbox_off_call_but_a_deny_rule_does() {
    let s = on().await;
    let harness_rule = |effect: &str, pattern: &str| {
        rule(
            ("harness", "claude"),
            "Bash",
            "exact",
            effect,
            pattern,
            3_600,
            Some("no"),
        )
    };
    make_rule(s.addr, &harness_rule("allow", "touch /tmp/kbperm-s")).await;
    make_rule(s.addr, &harness_rule("deny", "touch /tmp/kbperm-d")).await;

    // The plain command is answered by the allow rule.
    let (_, v) = perm(s.addr, "claude-sb-0", "touch /tmp/kbperm-s").await;
    assert_eq!(v["state"], "allow", "{v}");

    // The same command with the sandbox switched off waits for the operator.
    let addr = s.addr;
    let flagged = |sid: &'static str, cmd: &'static str, extra: Value| async move {
        let mut input = json!({"command": cmd});
        for (k, val) in extra.as_object().unwrap() {
            input[k] = val.clone();
        }
        perm_tool_input(addr, sid, input).await
    };
    let (st, v) = flagged(
        "claude-sb-1",
        "touch /tmp/kbperm-s",
        json!({"dangerouslyDisableSandbox": true}),
    )
    .await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(v["state"], "pending-operator", "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    assert!(
        decisions(&s.paths).len() == 1,
        "only the plain call was decided"
    );
    // The card names the flag plainly, in the argument and in the note.
    let show = get_json(s.addr, &format!("/api/dispatch/{id}")).await;
    assert_eq!(
        show["answers"]["args_scrubbed"],
        "touch /tmp/kbperm-s [sandbox off]"
    );
    assert_eq!(
        show["consent_note"],
        "This call asks to run OUTSIDE the sandbox; standing allow rules do not cover it.",
        "{show}"
    );

    // A flag that is not the JSON boolean true is not the flag.
    for (i, val) in [json!(false), json!("true"), json!(1)]
        .into_iter()
        .enumerate()
    {
        let sid: &'static str = ["claude-sb-f0", "claude-sb-f1", "claude-sb-f2"][i];
        let (_, v) = flagged(
            sid,
            "touch /tmp/kbperm-s",
            json!({"dangerouslyDisableSandbox": val}),
        )
        .await;
        assert_eq!(v["state"], "allow", "{val}: {v}");
    }

    // A deny rule still answers the flagged call.
    let (_, v) = flagged(
        "claude-sb-2",
        "touch /tmp/kbperm-d",
        json!({"dangerouslyDisableSandbox": true}),
    )
    .await;
    assert_eq!(v["state"], "deny", "{v}");
}

/// DISPFIX3 decision: `run_in_background` does not change the verdict (the
/// rule answers the same command), but the ledger text names the flag.
#[tokio::test]
async fn a_background_call_is_still_answered_by_the_rule_and_the_row_names_the_flag() {
    let s = on().await;
    make_rule(
        s.addr,
        &rule(
            ("harness", "claude"),
            "Bash",
            "exact",
            "allow",
            "touch /tmp/kbperm-b",
            3_600,
            None,
        ),
    )
    .await;
    let (_, v) = perm_tool_input(
        s.addr,
        "claude-bg-0",
        json!({"command": "touch /tmp/kbperm-b", "run_in_background": true}),
    )
    .await;
    assert_eq!(v["state"], "allow", "{v}");
    let id = v["id"].as_str().unwrap();
    let show = get_json(s.addr, &format!("/api/dispatch/{id}")).await;
    assert_eq!(
        show["answers"]["args_scrubbed"],
        "touch /tmp/kbperm-b [background]"
    );
    // No sandbox note for a background call.
    assert!(
        show.get("consent_note").is_none_or(|n| n.is_null()),
        "{show}"
    );
}

/// A permission request with an explicit `tool_input`.
async fn perm_tool_input(addr: std::net::SocketAddr, sid: &str, input: Value) -> (u16, Value) {
    perm_tool(addr, sid, "Bash", input).await
}

// DISP44: an omp command the extension cut (`truncated: true`) never reaches
// the rule seam as complete, whatever its length.
#[tokio::test]
async fn a_truncated_omp_command_is_never_answered_by_a_standing_allow_rule() {
    let s = on().await;
    let rid = make_rule(s.addr, &bash_rule("prefix", "allow", "npm test", None)).await;
    let post = |truncated: Option<bool>| {
        let mut body = json!({
            "session_id": SID, "tool_name": "bash", "harness": "omp",
            "tool_input": {"command": "npm test --silent"},
        });
        if let Some(t) = truncated {
            body["truncated"] = json!(t);
        }
        let req = reqwest::Client::new()
            .post(format!("http://{}/api/dispatch/perm", s.addr))
            .header("Content-Type", "application/json")
            .body(body.to_string());
        async move { parsed(send(req).await) }
    };
    // Control: the same short command, not flagged, is answered by the rule.
    let (st, v) = post(Some(false)).await;
    assert_eq!((st, v["state"].as_str()), (202, Some("allow")), "{v}");
    assert_eq!(v["rule_id"], rid);
    // Flagged: it queues for the operator and no rule answers it.
    let (st, v) = post(Some(true)).await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    assert!(v.get("rule_id").is_none(), "{v}");
    let id = v["id"].as_str().unwrap();
    let row = ledger_rows(&s.paths)
        .into_iter()
        .find(|r| r.id == id)
        .unwrap();
    assert!(
        row.answers
            .as_ref()
            .unwrap()
            .args_scrubbed
            .ends_with("...[truncated]"),
        "the card must carry the marker"
    );
    assert_eq!(
        list_rules(s.addr).await[0]["use_count"],
        1,
        "only the control used the rule"
    );
}

// ---------------------------------------------------------------------------
// DISPSTALE: a rule's life wakes the board once per ledger row
// ---------------------------------------------------------------------------

#[tokio::test]
async fn creating_a_rule_and_a_rule_decided_request_each_emit_one_frame_per_row() {
    let s = on().await;
    let sse = common::Sse::start(s.addr).await;

    // "Always allow": the rule row wakes the board once.
    let rid = make_rule(
        s.addr,
        &bash_rule("exact", "allow", "touch /tmp/kbperm-a", None),
    )
    .await;
    let got = sse.settled(1).await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["id"], rid.as_str());
    assert_eq!(got[0]["kind"], "rule");

    // A request the rule decides: the permission row and the rule's approve
    // row, two frames, the second naming the queued state.
    let (st, v) = perm(s.addr, SID, "touch /tmp/kbperm-a").await;
    assert_eq!(st, 202, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let got = sse.settled(3).await;
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[1]["id"], id.as_str());
    assert_eq!(got[2]["kind"], "approve");
    assert_eq!(got[2]["of"], id.as_str());
    assert_eq!(got[2]["state"], "queued");

    // The hook's first poll delivers it: one more frame.
    assert_eq!(poll(s.addr, &id, SID).await["state"], "allow");
    let got = sse.settled(4).await;
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!(got[3]["kind"], "outcome");
    assert_eq!(got[3]["state"], "delivered");
}

/// A standing rule answers in the place of the operator, so nothing waits for
/// him: neither before nor after the report of the question arrives.
#[tokio::test]
async fn a_rule_ends_the_question_it_answers() {
    let s = on().await;
    let cmd = "touch /tmp/kbperm-q";
    make_rule(s.addr, &bash_rule("exact", "allow", cmd, None)).await;
    let asked = chrono::Utc::now();
    let report = json!({
        "v": 1, "session_id": SID, "harness": "claude", "event": "blocked",
        "at": asked.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "at_ms": asked.timestamp_millis(), "cwd": "/work/proj", "pid": 7777,
        "detail": {"tool": "Bash",
                   "request": {"kind": "permission", "tool": "Bash", "summary": cmd}},
    });
    let reports = || async {
        let req = reqwest::Client::new()
            .post(format!("http://{}/api/sessions/beat", s.addr))
            .header("Origin", BEAT_ORIGIN)
            .json(&report);
        assert_eq!(send(req).await.0, 200);
        let v = get_json(s.addr, "/api/sessions/live-status").await;
        let rows = v["sessions"].as_array().unwrap().clone();
        let row = rows.into_iter().find(|r| r["session_id"] == SID);
        row.expect("a live row")["blocked"].clone()
    };
    assert_eq!(reports().await, true);
    assert_eq!(perm(s.addr, SID, cmd).await.1["state"], "allow");
    // The same report again, as if it had been slower than the answer.
    assert_eq!(reports().await, false);
}
