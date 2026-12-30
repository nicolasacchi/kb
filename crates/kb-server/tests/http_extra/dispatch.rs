//! kbt2 DISP12 route tests: `GET /api/dispatch` and `GET /api/dispatch/{id}`
//! over a hand-seeded ledger. The ledger is written through
//! `DispatchLedger::append` in test setup (the daemon has no write path in
//! this unit), so every assertion is about the READ side: the derived
//! state, the `actor` legibility, the filters, the gates and the fact that a
//! read never touches the ledger bytes.
use crate::common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ServerSection, UiSection,
};
use kb_core::dispatch::{
    Actor, Consent, DispatchLedger, FromKind, Kind, NewRow, OutcomeState, Strength, Target,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::Value;
use std::collections::BTreeMap;

const TOKEN: &str = "test-token-dispatch-fixture";

fn kb_section(path: std::path::PathBuf) -> KbSection {
    KbSection {
        path,
        reconcile_secs: None,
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
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    }
}

/// Boot the in-process daemon with `[dispatch] enabled = <enabled>`. The
/// ledger is seeded BEFORE boot so the daemon's lazy handle sees it.
async fn boot(
    enabled: bool,
    seed: impl FnOnce(&KbPaths),
) -> (tempfile::TempDir, std::net::SocketAddr, KbPaths) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    let daemon_name = format!(
        "test-dispatch-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
    let mut cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        server: ServerSection::default(),
        ui: UiSection::default(),
        indexer: Default::default(),
        share: Default::default(),
        webhooks: None,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        storage: Default::default(),
        retention: Default::default(),
        backup: Default::default(),
        identity: Default::default(),
        memory: Default::default(),
        kb: kb_map,
        projects: Default::default(),
        host_paths: Default::default(),
        sessions: Default::default(),
        terminal: Default::default(),
        dispatch: Default::default(),
        reader: Default::default(),
        guest: Default::default(),
        ebook: None,
    };
    cfg.dispatch.enabled = Some(enabled);
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), TOKEN).unwrap();
    seed(&paths);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr, paths)
}

fn session(id: &str, harness: &str) -> Actor {
    Actor {
        kind: FromKind::Session,
        id: id.into(),
        harness: harness.into(),
        strength: Strength::Claimed,
    }
}

fn operator() -> Actor {
    Actor {
        kind: FromKind::Operator,
        id: "operator".into(),
        harness: String::new(),
        strength: Strength::Operator,
    }
}

fn target(sid: &str, harness: &str, cwd: &str) -> Target {
    Target {
        session_id: Some(sid.into()),
        term_id: None,
        harness: harness.into(),
        cwd_basename: cwd.into(),
    }
}

/// The marker the seed plants and the test swaps for a runtime-assembled
/// token (as if an older scrub had missed it).
const PLANT: &str = "planted-marker-xyz";

fn secret() -> String {
    format!("{}{}", "AKIA", "ABCDEFGHIJKLMNOP")
}

/// The seeded ledger (ids are `d-<seq>`):
///
/// ```text
/// d-1  send   s-aa11(claude) -> s-bb22(omp, repo)   free   : delivered, then seen (unconfirmed)
/// d-2  outcome delivered of d-1
/// d-3  outcome seen (unconfirmed) of d-1
/// d-4  reply  s-bb22 -> s-aa11, parent d-1, free     : replied (body carries the planted text)
/// d-5  outcome replied of d-4
/// d-6  send   s-bb22 -> s-cc33, parent d-1, operator : refused:denied
/// d-7  deny   (operator) of d-6
/// d-8  ask    s-cc33 -> s-dd44, parent d-6, depth 2  : queued (a depth-2 chain)
/// d-9  start  operator -> new claude session (other) : pending-operator
/// d-10 send   s-ee55 -> s-ff66                       : expired
/// d-11 outcome expired of d-10
/// d-12 send   s-ee55 -> s-ff66                       : cancelled
/// d-13 outcome cancelled of d-12
/// d-14 send   s-ee55 -> s-ff66                       : ended
/// d-15 outcome delivered of d-14
/// d-16 outcome ended of d-14
/// ```
fn seed_ledger(paths: &KbPaths) {
    let l = DispatchLedger::open(paths).unwrap();
    let free = |mut n: NewRow<'static>| {
        n.consent = Consent::Free;
        n
    };
    let mut n = free(NewRow::new(100, Kind::Send, session("s-aa11", "claude")));
    n.to = Some(target("s-bb22", "omp", "repo"));
    n.body_raw = Some("please look at the failing test");
    l.append(n).unwrap();
    for (at, st, reason) in [
        (101, OutcomeState::Delivered, None),
        (102, OutcomeState::Seen, Some("unconfirmed")),
    ] {
        let mut o = NewRow::new(at, Kind::Outcome, operator());
        o.of = Some("d-1".into());
        o.state = Some(st);
        o.reason = reason.map(str::to_string);
        l.append(o).unwrap();
    }
    let mut n = free(NewRow::new(103, Kind::Reply, session("s-bb22", "omp")));
    n.to = Some(target("s-aa11", "claude", "work"));
    n.parent = Some("d-1".into());
    n.root = Some("d-1".into());
    n.depth = 1;
    n.body_raw = Some(PLANT);
    l.append(n).unwrap();
    let mut o = NewRow::new(104, Kind::Outcome, operator());
    o.of = Some("d-4".into());
    o.state = Some(OutcomeState::Replied);
    l.append(o).unwrap();
    let mut n = NewRow::new(105, Kind::Send, session("s-bb22", "omp"));
    n.to = Some(target("s-cc33", "codex", "repo"));
    n.parent = Some("d-1".into());
    n.root = Some("d-1".into());
    n.depth = 1;
    n.consent = Consent::Operator;
    n.body_raw = Some("child task");
    l.append(n).unwrap();
    let mut d = NewRow::new(106, Kind::Deny, operator());
    d.of = Some("d-6".into());
    d.reason = Some("not now".into());
    l.append(d).unwrap();
    let mut n = free(NewRow::new(107, Kind::Ask, session("s-cc33", "codex")));
    n.to = Some(target("s-dd44", "claude", "repo"));
    n.parent = Some("d-6".into());
    n.root = Some("d-1".into());
    n.depth = 2;
    n.body_raw = Some("which branch?");
    l.append(n).unwrap();
    let mut n = NewRow::new(108, Kind::Start, operator());
    n.to = Some(Target {
        session_id: None,
        term_id: None,
        harness: "claude".into(),
        cwd_basename: "other".into(),
    });
    n.consent = Consent::Operator;
    n.body_raw = Some("start work");
    l.append(n).unwrap();
    for (sendat, outs) in [
        (109, vec![OutcomeState::Expired]),
        (111, vec![OutcomeState::Cancelled]),
        (113, vec![OutcomeState::Delivered, OutcomeState::Ended]),
    ] {
        let mut n = free(NewRow::new(sendat, Kind::Send, session("s-ee55", "claude")));
        n.to = Some(target("s-ff66", "omp", "repo"));
        n.body_raw = Some("noise");
        let sent = l.append(n).unwrap();
        for (i, st) in outs.into_iter().enumerate() {
            let mut o = NewRow::new(sendat + 1 + i as i64, Kind::Outcome, operator());
            o.of = Some(sent.id.clone());
            o.state = Some(st);
            l.append(o).unwrap();
        }
    }
    // Plant an unscrubbed secret the way an older scrub would have left it.
    let path = l.ledger_path();
    let raw = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, raw.replace(PLANT, &format!("token {}", secret()))).unwrap();
}

fn url(addr: std::net::SocketAddr, path: &str) -> String {
    format!("http://{addr}{path}")
}

async fn get_json(addr: std::net::SocketAddr, path: &str) -> Value {
    let resp = reqwest::get(url(addr, path)).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200, "GET {path}");
    resp.json().await.unwrap()
}

async fn ids(addr: std::net::SocketAddr, query: &str) -> Vec<String> {
    let v = get_json(addr, &format!("/api/dispatch{query}")).await;
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect()
}

fn off_loopback(addr: std::net::SocketAddr, path: &str, bearer: bool) -> reqwest::RequestBuilder {
    let mut r = reqwest::Client::new()
        .get(url(addr, path))
        .header("X-Forwarded-For", "203.0.113.9");
    if bearer {
        r = r.header("Authorization", format!("Bearer {TOKEN}"));
    }
    r
}

#[tokio::test]
async fn list_is_newest_first_acts_only_with_derived_states() {
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    let v = get_json(addr, "/api/dispatch?limit=200").await;
    let items = v["items"].as_array().unwrap();
    let got: Vec<(&str, &str)> = items
        .iter()
        .map(|i| (i["id"].as_str().unwrap(), i["state"].as_str().unwrap()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("d-14", "ended"),
            ("d-12", "cancelled"),
            ("d-10", "expired"),
            ("d-9", "pending-operator"),
            ("d-8", "queued"),
            ("d-6", "refused:denied"),
            ("d-4", "replied"),
            ("d-1", "seen"),
        ],
        "acts only (approve/deny/outcome rows are not list items), newest first"
    );
    assert!(v["next_cursor"].is_null());
    // The seen-on-unconfirmed label rides the act.
    let d1 = items.iter().find(|i| i["id"] == "d-1").unwrap();
    assert_eq!(d1["unconfirmed"], true);
    assert_eq!(
        items.iter().find(|i| i["id"] == "d-4").unwrap()["unconfirmed"],
        false
    );
}

#[tokio::test]
async fn every_row_names_who_did_what_to_whom() {
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    let v = get_json(addr, "/api/dispatch?limit=200").await;
    let items = v["items"].as_array().unwrap();
    let d1 = items.iter().find(|i| i["id"] == "d-1").unwrap();
    assert_eq!(d1["actor"]["label"], "claimed");
    assert_eq!(d1["actor"]["kind"], "session");
    assert_eq!(d1["actor"]["id"], "s-aa11");
    assert_eq!(d1["actor"]["harness"], "claude");
    assert_eq!(d1["actor"]["strength"], "claimed");
    assert_eq!(d1["to"]["session_id"], "s-bb22");
    let d9 = items.iter().find(|i| i["id"] == "d-9").unwrap();
    assert_eq!(d9["actor"]["label"], "operator");
    let d8 = items.iter().find(|i| i["id"] == "d-8").unwrap();
    assert_eq!(d8["parent"], "d-6");
    assert_eq!(d8["root"], "d-1");
    // Each line names actor label, harness, session id, target and state.
    let t1 = d1["text"].as_str().unwrap();
    for want in [
        "d-1", "claimed", "claude", "s-aa11", "omp", "s-bb22", "(repo)", "send", "seen",
    ] {
        assert!(t1.contains(want), "{want} missing from: {t1}");
    }
    let t8 = d8["text"].as_str().unwrap();
    for want in [
        "codex",
        "s-cc33",
        "claude",
        "s-dd44",
        "ask",
        "queued",
        "parent d-6",
        "root d-1",
    ] {
        assert!(t8.contains(want), "{want} missing from: {t8}");
    }
    let t9 = d9["text"].as_str().unwrap();
    for want in ["operator", "start", "pending-operator", "claude", "(other)"] {
        assert!(t9.contains(want), "{want} missing from: {t9}");
    }
    // No row, line or response ever says "verified".
    for path in [
        "/api/dispatch?limit=200",
        "/api/dispatch/d-1",
        "/api/dispatch/d-8",
    ] {
        let raw = reqwest::get(url(addr, path))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(!raw.contains("verified"), "{path}: {raw}");
    }
}

#[tokio::test]
async fn a_stored_claimed_strength_stays_claimed_even_for_an_operator_kind() {
    let (_tmp, addr, _paths) = boot(true, |p| {
        let l = DispatchLedger::open(p).unwrap();
        let mut a = operator();
        a.strength = Strength::Claimed;
        let mut n = NewRow::new(1, Kind::Send, a);
        n.consent = Consent::Free;
        n.to = Some(target("s-bb22", "omp", "repo"));
        n.body_raw = Some("hi");
        l.append(n).unwrap();
    })
    .await;
    let v = get_json(addr, "/api/dispatch/d-1").await;
    assert_eq!(v["actor"]["kind"], "operator");
    assert_eq!(v["actor"]["label"], "claimed");
}

#[tokio::test]
async fn show_carries_state_parent_root_children_and_the_outcome_thread() {
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    let v = get_json(addr, "/api/dispatch/d-1").await;
    assert_eq!(v["state"], "seen");
    assert_eq!(v["unconfirmed"], true);
    assert_eq!(v["root"], "d-1");
    assert!(v["parent"].is_null());
    let children: Vec<(&str, &str)> = v["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["id"].as_str().unwrap(), c["state"].as_str().unwrap()))
        .collect();
    assert_eq!(
        children,
        vec![("d-4", "replied"), ("d-6", "refused:denied")]
    );
    let thread: Vec<(&str, &str, Option<&str>)> = v["thread"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["id"].as_str().unwrap(),
                t["kind"].as_str().unwrap(),
                t["state"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        thread,
        vec![
            ("d-2", "outcome", Some("delivered")),
            ("d-3", "outcome", Some("seen"))
        ]
    );
    let text = v["text"].as_str().unwrap();
    assert!(
        text.starts_with("d-1 claimed claude session s-aa11"),
        "{text}"
    );
    assert!(text.contains("child d-4"), "{text}");
    assert!(text.contains("d-2"), "{text}");

    // The denied child shows the deny row (with the operator label) in its thread.
    let v6 = get_json(addr, "/api/dispatch/d-6").await;
    assert_eq!(v6["state"], "refused:denied");
    assert_eq!(v6["thread"][0]["kind"], "deny");
    assert_eq!(v6["thread"][0]["actor"]["label"], "operator");
    assert_eq!(v6["thread"][0]["reason"], "not now");
    assert_eq!(v6["children"][0]["id"], "d-8");
    // Depth-2 chain: parent d-6, root d-1.
    let v8 = get_json(addr, "/api/dispatch/d-8").await;
    assert_eq!(v8["parent"], "d-6");
    assert_eq!(v8["root"], "d-1");
    assert_eq!(v8["depth"], 2);
}

#[tokio::test]
async fn show_unknown_or_malformed_or_non_act_ids_are_404_dispatch_unknown() {
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    for id in ["d-999", "nope", "d-", "d-1x", "d-2"] {
        let resp = reqwest::get(url(addr, &format!("/api/dispatch/{id}")))
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 404, "{id}");
        let v: Value = resp.json().await.unwrap();
        assert_eq!(v["code"], "dispatch-unknown", "{id}: {v}");
    }
}

#[tokio::test]
async fn session_filter_matches_sender_target_and_the_thread_chain() {
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    // Sender side AND target side: d-1 (from s-aa11), d-4 (to s-aa11), plus
    // the acts whose parent chain passes through them (d-6 and d-8 hang off
    // d-1, a depth-2 chain).
    assert_eq!(
        ids(addr, "?session=s-aa11").await,
        ["d-8", "d-6", "d-4", "d-1"]
    );
    // A pure target (no act of its own): the act aimed at it only.
    assert_eq!(ids(addr, "?session=s-dd44").await, ["d-8"]);
    // Sender side only (s-cc33 sends d-8 and is d-6's target).
    assert_eq!(ids(addr, "?session=s-cc33").await, ["d-8", "d-6"]);
    // An unrelated session sees only its own.
    assert_eq!(ids(addr, "?session=s-ee55").await, ["d-14", "d-12", "d-10"]);
    assert!(ids(addr, "?session=s-nobody").await.is_empty());
}

#[tokio::test]
async fn state_kind_and_root_filters_and_refused_prefix() {
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    assert_eq!(
        ids(addr, "?state=refused").await,
        ["d-6"],
        "refused matches refused:*"
    );
    assert_eq!(ids(addr, "?state=refused:denied").await, ["d-6"]);
    assert!(ids(addr, "?state=refused:other").await.is_empty());
    assert_eq!(ids(addr, "?state=queued,replied").await, ["d-8", "d-4"]);
    assert_eq!(ids(addr, "?kind=ask,reply").await, ["d-8", "d-4"]);
    assert_eq!(ids(addr, "?root=d-1").await, ["d-8", "d-6", "d-4", "d-1"]);
    assert_eq!(
        ids(addr, "?session=s-aa11&state=replied&kind=reply&root=d-1").await,
        ["d-4"],
        "filters AND"
    );
}

#[tokio::test]
async fn unknown_filter_values_and_params_are_400_never_ignored() {
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    for q in [
        "?state=bogus",
        "?kind=approve",
        "?kind=nonsense",
        "?root=1",
        "?limit=0",
        "?limit=abc",
        "?cursor=x",
        "?session=",
        "?mystery=1",
    ] {
        let resp = reqwest::get(url(addr, &format!("/api/dispatch{q}")))
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{q}");
        let v: Value = resp.json().await.unwrap();
        assert_eq!(v["code"], "bad-filter", "{q}: {v}");
    }
}

#[tokio::test]
async fn pagination_walks_newest_first_with_an_exclusive_seq_cursor() {
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    let p1 = get_json(addr, "/api/dispatch?limit=3").await;
    let page1: Vec<&str> = p1["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(page1, ["d-14", "d-12", "d-10"]);
    let cursor = p1["next_cursor"].as_u64().expect("more pages");
    assert_eq!(cursor, 10, "the last seq on the page");
    let p2 = get_json(addr, &format!("/api/dispatch?limit=3&cursor={cursor}")).await;
    let page2: Vec<&str> = p2["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(page2, ["d-9", "d-8", "d-6"]);
    let p3 = get_json(
        addr,
        &format!("/api/dispatch?limit=3&cursor={}", p2["next_cursor"]),
    )
    .await;
    let page3: Vec<&str> = p3["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(page3, ["d-4", "d-1"]);
    assert!(p3["next_cursor"].is_null(), "the end of the list");
    // An over-cap limit is clamped, not refused.
    assert_eq!(
        get_json(addr, "/api/dispatch?limit=100000").await["items"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
}

#[tokio::test]
async fn disabled_is_an_empty_404_and_creates_no_dispatch_dir() {
    let (_tmp, addr, paths) = boot(false, |_| {}).await;
    for path in [
        "/api/dispatch",
        "/api/dispatch/d-1",
        "/api/dispatch?state=bogus",
    ] {
        let resp = reqwest::get(url(addr, path)).await.unwrap();
        assert_eq!(resp.status().as_u16(), 404, "{path}");
        assert!(resp.bytes().await.unwrap().is_empty(), "{path}: bodiless");
    }
    assert!(
        !paths.dispatch_dir().exists(),
        "a disabled daemon never creates dispatch/"
    );
}

#[tokio::test]
async fn token_less_off_loopback_is_401_and_a_bearer_is_admitted() {
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    for path in ["/api/dispatch", "/api/dispatch/d-1"] {
        let resp = off_loopback(addr, path, false).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 401, "{path}");
        let resp = off_loopback(addr, path, true).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 200, "{path} with the token");
    }
}

#[tokio::test]
async fn disabled_off_loopback_without_a_token_is_still_401_not_404() {
    // auth_bearer runs first: a token-less stranger learns nothing, not even
    // that the tier is off.
    let (_tmp, addr, _paths) = boot(false, |_| {}).await;
    let resp = off_loopback(addr, "/api/dispatch", false)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 401);
}

#[tokio::test]
async fn stored_text_is_rescrubbed_off_loopback_and_returned_as_stored_on_loopback() {
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    let tok = secret();
    // Loopback: the stored text, untouched.
    let raw = reqwest::get(url(addr, "/api/dispatch/d-4"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        raw.contains(&tok),
        "loopback returns the stored text: {raw}"
    );
    let loop_v: Value = serde_json::from_str(&raw).unwrap();
    // Off loopback (with a token): masked, in the single read and the list.
    for path in ["/api/dispatch/d-4", "/api/dispatch?limit=200"] {
        let raw = off_loopback(addr, path, true)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(
            !raw.contains(&tok),
            "{path} leaked the planted token: {raw}"
        );
    }
    let v: Value = off_loopback(addr, "/api/dispatch/d-4", true)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        v["body"]["len"], loop_v["body"]["len"],
        "len stays the stored value"
    );
    assert_eq!(
        v["body"]["sha256"], loop_v["body"]["sha256"],
        "sha256 stays the stored value"
    );
    assert_ne!(v["body"]["scrubbed"], loop_v["body"]["scrubbed"]);
}

#[tokio::test]
async fn a_read_never_writes_the_ledger() {
    let (_tmp, addr, paths) = boot(true, seed_ledger).await;
    let file = paths.dispatch_ledger_file();
    let before = std::fs::read(&file).unwrap();
    let dir_before: Vec<_> = std::fs::read_dir(paths.dispatch_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    for path in [
        "/api/dispatch",
        "/api/dispatch?session=s-aa11",
        "/api/dispatch/d-1",
        "/api/dispatch/d-999",
    ] {
        let _ = reqwest::get(url(addr, path)).await.unwrap().text().await;
        let _ = off_loopback(addr, path, true)
            .send()
            .await
            .unwrap()
            .text()
            .await;
    }
    assert_eq!(
        std::fs::read(&file).unwrap(),
        before,
        "ledger bytes unchanged"
    );
    let dir_after: Vec<_> = std::fs::read_dir(paths.dispatch_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(dir_after, dir_before, "no file created beside the ledger");
}

#[tokio::test]
async fn reads_emit_no_dispatch_event() {
    use futures::StreamExt;
    let (_tmp, addr, _paths) = boot(true, seed_ledger).await;
    let resp = reqwest::Client::new()
        .get(url(addr, "/api/events?types=dispatch.*"))
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    let _ = reqwest::get(url(addr, "/api/dispatch"))
        .await
        .unwrap()
        .text()
        .await;
    let _ = reqwest::get(url(addr, "/api/dispatch/d-1"))
        .await
        .unwrap()
        .text()
        .await;
    let mut stream = resp.bytes_stream();
    let mut got = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(800);
    while let Ok(Some(Ok(chunk))) = tokio::time::timeout_at(deadline, stream.next()).await {
        got.push_str(&String::from_utf8_lossy(&chunk));
    }
    assert!(!got.contains("dispatch.updated"), "reads never emit: {got}");
}

#[tokio::test]
async fn schema_declares_dispatch_updated_without_any_text_key() {
    let (_tmp, addr, _paths) = boot(true, |_| {}).await;
    let resp = reqwest::get(url(addr, "/api/events.schema.json"))
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: Value = resp.json().await.unwrap();
    assert!(
        v["types"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t == "dispatch.updated"),
        "{v}"
    );
    let resp = reqwest::get(url(addr, "/api/events/schema/dispatch.updated/v1"))
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: Value = resp.json().await.unwrap();
    let keys: Vec<&str> = v["payload"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "seq",
            "id",
            "kind",
            "of?",
            "root",
            "state",
            "from_session?",
            "to_session?",
            "act_from_session?",
            "act_to_session?"
        ]
    );
    for k in keys {
        assert!(!["body", "text", "args", "question", "reason"].contains(&k));
    }
}

/// Every stored identity string the JSON carries is re-scrubbed off
/// loopback (and returned as stored on loopback), not only the free text.
/// `DispatchLedger::append` scrubs these at write time, so the ledger file
/// is rewritten the way an older scrub would have left it.
#[tokio::test]
async fn stored_identity_strings_are_rescrubbed_off_loopback_field_by_field() {
    let token = |c: char| format!("AKIAABCDEFGHIJKLMNO{c}");
    // (marker, json pointer, path it is read from)
    let fields: [(&str, &str, &str, char); 9] = [
        ("MK_ACTID", "/actor/id", "/api/dispatch/d-1", 'A'),
        ("MK_ACTHARN", "/actor/harness", "/api/dispatch/d-1", 'B'),
        ("MK_TOSID", "/to/session_id", "/api/dispatch/d-1", 'C'),
        ("MK_TOTERM", "/to/term_id", "/api/dispatch/d-1", 'D'),
        ("MK_TOHARN", "/to/harness", "/api/dispatch/d-1", 'E'),
        ("MK_TOCWD", "/to/cwd_basename", "/api/dispatch/d-1", 'F'),
        ("MK_RULE", "/rule_id", "/api/dispatch/d-3", 'G'),
        ("MK_THRID", "/thread/0/actor/id", "/api/dispatch/d-1", 'H'),
        (
            "MK_THRHARN",
            "/thread/0/actor/harness",
            "/api/dispatch/d-1",
            'I',
        ),
    ];
    let (_tmp, addr, _paths) = boot(true, |paths| {
        let l = DispatchLedger::open(paths).unwrap();
        let mut n = NewRow::new(100, Kind::Send, session("MK_ACTID", "MK_ACTHARN"));
        n.to = Some(Target {
            session_id: Some("MK_TOSID".into()),
            term_id: Some("MK_TOTERM".into()),
            harness: "MK_TOHARN".into(),
            cwd_basename: "MK_TOCWD".into(),
        });
        n.consent = Consent::Free;
        n.body_raw = Some("hello");
        l.append(n).unwrap();
        let mut o = NewRow::new(101, Kind::Outcome, session("MK_THRID", "MK_THRHARN"));
        o.of = Some("d-1".into());
        o.state = Some(OutcomeState::Delivered);
        l.append(o).unwrap();
        let mut r = NewRow::new(102, Kind::Rule, operator());
        r.rule_id = Some("MK_RULE".into());
        l.append(r).unwrap();
        let path = l.ledger_path();
        let mut raw = std::fs::read_to_string(&path).unwrap();
        for (marker, _, _, c) in fields {
            raw = raw.replace(marker, &token(c));
        }
        std::fs::write(&path, raw).unwrap();
    })
    .await;
    for (marker, pointer, path, c) in fields {
        let tok = token(c);
        let loop_v = get_json(addr, path).await;
        assert_eq!(
            loop_v.pointer(pointer).and_then(|v| v.as_str()),
            Some(tok.as_str()),
            "{marker}: loopback returns {pointer} as stored: {loop_v}"
        );
        let raw = off_loopback(addr, path, true)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(!raw.contains(&tok), "{marker}: {pointer} leaked: {raw}");
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert!(
            v.pointer(pointer)
                .and_then(|x| x.as_str())
                .is_some_and(|x| x.contains("redacted")),
            "{marker}: {pointer} is redacted off loopback: {raw}"
        );
    }
    // The list carries the same actor / to / rule_id strings.
    let raw = off_loopback(addr, "/api/dispatch?limit=200", true)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    for (marker, _, _, c) in fields {
        assert!(
            !raw.contains(&token(c)),
            "{marker} leaked in the list: {raw}"
        );
    }
}

/// kbt2 DISP23: a reply row whose `of` is the act flips a delivered act to
/// `replied`, but only while the reply is itself live. The read route has to
/// see the rows that act on the reply (its refusal) to know that.
#[tokio::test]
async fn a_reply_flips_the_act_it_answers_only_while_the_reply_is_live() {
    let (_tmp, addr, _paths) = boot(true, |paths| {
        let l = DispatchLedger::open(paths).unwrap();
        let free = |mut n: NewRow<'static>| {
            n.consent = Consent::Free;
            n
        };
        let delivered = |at: i64, of: &str| {
            let mut o = NewRow::new(at, Kind::Outcome, operator());
            o.of = Some(of.into());
            o.state = Some(OutcomeState::Delivered);
            o
        };
        // d-1 answered by a reply that was then refused; d-4 answered by a
        // live reply; d-7 answered by a reply still waiting for the operator.
        for (at, from, to, body) in [
            (100, "s-aa11", "s-bb22", "one"),
            (110, "s-aa11", "s-bb33", "two"),
            (120, "s-aa11", "s-bb44", "three"),
        ] {
            let mut n = free(NewRow::new(at, Kind::Send, session(from, "claude")));
            n.to = Some(target(to, "omp", "repo"));
            n.body_raw = Some(body);
            l.append(n).unwrap();
        }
        // d-1..d-3 are the sends; the rest are outcomes and replies.
        l.append(delivered(130, "d-1")).unwrap(); // d-4
        l.append(delivered(131, "d-2")).unwrap(); // d-5
        l.append(delivered(132, "d-3")).unwrap(); // d-6
        let mut r = free(NewRow::new(140, Kind::Reply, session("s-bb22", "omp")));
        r.of = Some("d-1".into());
        r.to = Some(target("s-aa11", "claude", "work"));
        r.body_raw = Some("refused later");
        l.append(r).unwrap(); // d-7
        let mut o = NewRow::new(141, Kind::Outcome, operator());
        o.of = Some("d-7".into());
        o.state = Some(OutcomeState::Refused);
        o.reason = Some("target-blocked".into());
        l.append(o).unwrap(); // d-8
        let mut r = free(NewRow::new(142, Kind::Reply, session("s-bb33", "omp")));
        r.of = Some("d-2".into());
        r.to = Some(target("s-aa11", "claude", "work"));
        r.body_raw = Some("live");
        l.append(r).unwrap(); // d-9
        let mut r = NewRow::new(143, Kind::Reply, session("s-bb99", "omp"));
        r.consent = Consent::Operator;
        r.of = Some("d-3".into());
        r.to = Some(target("s-aa11", "claude", "work"));
        r.body_raw = Some("a stranger");
        l.append(r).unwrap(); // d-10
    })
    .await;
    assert_eq!(
        get_json(addr, "/api/dispatch/d-1").await["state"],
        "delivered"
    );
    assert_eq!(
        get_json(addr, "/api/dispatch/d-2").await["state"],
        "replied"
    );
    assert_eq!(
        get_json(addr, "/api/dispatch/d-3").await["state"],
        "delivered"
    );
}
