//! [`crate::session_links`] with the terminals: an act learns its session at the
//! one point every binding path goes through, and an agent can only report for
//! itself.

use super::groups::{self, Listed};
use super::rebind;
use super::when_done::tests::{hears, rig, SID, TERM};
use crate::routes::terms::TermItem;
use crate::session_links::{
    bound, failed, name_rows, opened_in, plan, report, settle, ways_of, Act,
};
use crate::state::KbHandles;
use axum::extract::State;
use axum::http::StatusCode;
use kb_core::sessions::links::{
    fold_ledger, parse_ledger, LedgerRow, LinkBy, LinkKind, LinkState, SessionWay,
};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// `kind` from the session `s0`, asked for by the operator.
fn from_s0(kind: LinkKind) -> Act {
    Act {
        kind,
        by: LinkBy::You,
        from: "s0".to_string(),
        harness: "omp".to_string(),
    }
}

fn written(state: &KbHandles) -> Vec<LedgerRow> {
    let text = std::fs::read_to_string(state.paths.session_links_file()).unwrap_or_default();
    parse_ledger(&text).unwrap()
}

fn acts(state: &KbHandles) -> Vec<LedgerRow> {
    fold_ledger(&written(state))
}

async fn origin(state: &KbHandles, sid: &str) -> Option<SessionWay> {
    ways_of(state, sid).await.origin
}

/// The act of `TERM` once it is no longer waiting.
async fn ended(state: &KbHandles) -> LinkState {
    for _ in 0..200 {
        let acts = acts(state);
        if acts[0].state != LinkState::Planned {
            return acts[0].state;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    LinkState::Planned
}

async fn row_of(state: &KbHandles) -> TermItem {
    let mut rows = [serde_json::from_value::<TermItem>(json!({"id": TERM})).unwrap()];
    name_rows(state, &mut rows).await;
    let [row] = rows;
    row
}

fn told(state: &KbHandles) -> Vec<Value> {
    let events = state.bus.snapshot_since(0);
    let ours = events.iter().filter(|e| e.type_ == "session.link");
    ours.map(|e| e.payload.clone()).collect()
}

#[tokio::test]
async fn the_first_verified_session_completes_the_act_once() {
    let rig = rig().await;
    let state = &rig.state;
    let act = plan(state, from_s0(LinkKind::Handover)).await.unwrap();
    opened_in(state, &act, TERM).await;
    // Before the session begins its terminal knows where it is from.
    let waits = row_of(state).await.origin.expect("the act");
    assert_eq!(waits.session_id.as_deref(), Some("s0"));
    assert_eq!((waits.state, waits.captured), (LinkState::Planned, false));

    hears(state, "start", json!({})).await;
    assert_eq!(ended(state).await, LinkState::Opened);
    let from = origin(state, SID).await.expect("a link");
    assert_eq!(from.session_id.as_deref(), Some("s0"));
    assert_eq!((from.kind, from.by), (LinkKind::Handover, LinkBy::You));
    // Not saved yet: the other side leads to the terminal.
    let ways = ways_of(state, "s0").await;
    assert_eq!(ways.ways.len(), 1);
    assert_eq!(ways.ways[0].session_id.as_deref(), Some(SID));
    assert_eq!(ways.ways[0].term.as_deref(), Some(TERM));
    assert!(!ways.ways[0].captured && ways.ways[0].title.is_none());
    assert_eq!(ways.continued_in()[0].session_id, SID);

    let lines = written(state).len();
    let events = told(state).len();
    for _ in 0..2 {
        bound(state, SID, TERM).await;
        groups::bound(state, "s1-p02", TERM).await;
    }
    assert_eq!((written(state).len(), told(state).len()), (lines, events));
}

#[tokio::test]
async fn a_session_the_runner_attests_completes_the_act_too() {
    let rig = rig().await;
    let state = &rig.state;
    let act = plan(state, from_s0(LinkKind::Way)).await.unwrap();
    opened_in(state, &act, TERM).await;
    let attested = json!([{
        "id": TERM, "pane_pid": 7, "harness": "omp", "cwd": "/w", "session_id": SID,
    }]);
    rig.answers("term_sessions", &attested.to_string());
    rebind::rebind_for(state, SID, None, Duration::ZERO).await;
    assert_eq!(ended(state).await, LinkState::Opened);
    assert_eq!(origin(state, SID).await.unwrap().kind, LinkKind::Way);
}

#[tokio::test]
async fn a_session_that_began_before_its_terminal_was_known_is_linked() {
    let rig = rig().await;
    let state = &rig.state;
    let act = plan(state, from_s0(LinkKind::Started)).await.unwrap();
    hears(state, "start", json!({})).await;
    assert_eq!(acts(state)[0].state, LinkState::Planned);
    opened_in(state, &act, TERM).await;
    assert_eq!(acts(state)[0].state, LinkState::Opened);
    // A session of its own does not go on from the other.
    let ways = ways_of(state, SID).await;
    assert!(ways.origin.is_some() && ways.continued_from().is_none());
}

#[tokio::test]
async fn a_session_that_only_says_so_completes_nothing() {
    let rig = rig().await;
    let state = &rig.state;
    let act = plan(state, from_s0(LinkKind::Way)).await.unwrap();
    opened_in(state, &act, TERM).await;
    bound(state, "s-claims", TERM).await;
    assert_eq!(acts(state)[0].state, LinkState::Planned);
    assert!(origin(state, "s-claims").await.is_none());
}

#[tokio::test]
async fn a_session_that_opens_itself_again_came_from_nowhere() {
    let rig = rig().await;
    let state = &rig.state;
    let mut act = from_s0(LinkKind::Handover);
    act.from = SID.to_string();
    let act = plan(state, act).await.unwrap();
    opened_in(state, &act, TERM).await;
    hears(state, "start", json!({})).await;
    assert_eq!(ended(state).await, LinkState::Failed);
    assert!(origin(state, SID).await.is_none());
}

#[tokio::test]
async fn a_terminal_that_ends_first_is_a_failed_act() {
    let rig = rig().await;
    let state = &rig.state;
    let act = plan(state, from_s0(LinkKind::Way)).await.unwrap();
    opened_in(state, &act, TERM).await;
    let at = written(state)[0].at;
    // A list from before the terminal, and one that has it.
    settle(state, at, &[]).await;
    settle(state, at, &[(TERM.to_string(), Listed::Runs)]).await;
    assert_eq!(acts(state)[0].state, LinkState::Planned);
    settle(state, at, &[(TERM.to_string(), Listed::Over)]).await;
    assert_eq!(acts(state)[0].state, LinkState::Failed);
    assert!(row_of(state).await.origin.is_none());
    hears(state, "start", json!({})).await;
    groups::bound(state, SID, TERM).await;
    assert!(origin(state, SID).await.is_none());

    // One that nobody lists any more, and one that never got a terminal.
    let act = plan(state, from_s0(LinkKind::Way)).await.unwrap();
    opened_in(state, &act, "gone1111").await;
    plan(state, from_s0(LinkKind::Way)).await.unwrap();
    settle(state, at + 3_600, &[]).await;
    let states: Vec<LinkState> = acts(state).iter().map(|a| a.state).collect();
    assert_eq!(states, [LinkState::Failed; 3]);
}

#[tokio::test]
async fn two_acts_at_the_same_moment_are_two_whole_lines() {
    let rig = rig().await;
    let state = &rig.state;
    let (a, b) = tokio::join!(
        plan(state, from_s0(LinkKind::Way)),
        plan(state, from_s0(LinkKind::Back))
    );
    assert_ne!(a.unwrap(), b.unwrap());
    assert_eq!(written(state).len(), 2);
}

#[tokio::test]
async fn an_event_says_that_something_changed_and_nothing_else() {
    let rig = rig().await;
    let state = &rig.state;
    let act = plan(state, from_s0(LinkKind::Way)).await.unwrap();
    failed(state, &act).await;
    failed(state, &act).await;
    let told = told(state);
    assert_eq!(told.len(), 2, "{told:?}");
    for payload in &told {
        let keys: Vec<&String> = payload.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["rev"], "{payload}");
    }
    assert!(told[0]["rev"].as_u64() < told[1]["rev"].as_u64());
}

#[tokio::test]
async fn a_ledger_of_a_newer_kb_is_not_written_and_the_act_goes_on() {
    let rig = rig().await;
    let state = &rig.state;
    let file = state.paths.session_links_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let newer = "{\"schema\":\"kb-session-link/2\"}\n";
    std::fs::write(&file, newer).unwrap();
    assert!(plan(state, from_s0(LinkKind::Way)).await.is_err());
    opened_in(state, "l_x", TERM).await;
    hears(state, "start", json!({})).await;
    assert!(origin(state, SID).await.is_none());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), newer);
}

// ---- what an agent reports ----

fn asks(state: &str) -> Value {
    json!({
        "term": TERM, "session": SID, "request": "ask-d-1", "kind": "question",
        "state": state,
        "from": {"harness": "claude", "session_id": "s0"},
        "child": {"harness": "claude", "session_id": "s2"},
    })
}

async fn reports(state: &Arc<KbHandles>, body: &Value) -> (StatusCode, Value) {
    let resp = report(State(state.clone()), body.to_string().into()).await;
    let status = resp.status();
    let body = axum::body::to_bytes(resp.into_body(), 1 << 16).await;
    (status, serde_json::from_slice(&body.unwrap()).unwrap())
}

// invariant:4 the ordinary login writes `agent`, and only for a verified session
#[tokio::test]
async fn only_a_verified_session_reports_and_never_as_the_operator() {
    let rig = rig().await;
    let state = &rig.state;
    rig.answers("term_sessions", "[]");
    let (status, answer) = reports(state, &asks("planned")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(answer["type"], "urn:kb:errors:link-not-confirmed");
    assert!(written(state).is_empty());

    hears(state, "start", json!({})).await;
    for (key, value) in [
        ("by", json!("you")),
        ("proof", json!("act")),
        ("kind", json!("same")),
        ("kind", json!("continued")),
        ("request", json!("a b")),
        ("child", json!({"harness": "claude", "session_id": "s0"})),
        ("child", json!({"harness": "other", "session_id": "s2"})),
    ] {
        let mut body = asks("planned");
        body[key] = value;
        assert_eq!(
            reports(state, &body).await.0,
            StatusCode::BAD_REQUEST,
            "{key}"
        );
    }
    let mut other = asks("planned");
    other["session"] = json!("s9");
    assert_eq!(reports(state, &other).await.0, StatusCode::CONFLICT);
    assert!(written(state).is_empty());

    for (step, changed) in [
        ("planned", true),
        ("planned", false),
        ("opened", true),
        ("opened", false),
        ("failed", false),
    ] {
        let (status, answer) = reports(state, &asks(step)).await;
        assert_eq!(
            (status, &answer["changed"]),
            (StatusCode::OK, &json!(changed))
        );
    }
    let acts = acts(state);
    assert_eq!(acts.len(), 1);
    assert_eq!(
        (acts[0].by, acts[0].state),
        (LinkBy::Agent, LinkState::Opened)
    );
    assert_eq!(origin(state, "s2").await.unwrap().kind, LinkKind::Question);
}

// ---- what omp says of its own new session ----

async fn begins(state: &Arc<KbHandles>, came_from: Option<Value>) {
    state.terminals.term_dir.insert(TERM, 7);
    let mut beat = json!({
        "session_id": SID, "harness": "omp", "event": "start",
        "at": chrono::Utc::now().timestamp().to_string(), "term": TERM, "pid": 7,
        "detail": {},
    });
    if let Some(came_from) = came_from {
        beat["came_from"] = came_from;
    }
    let body = axum::Json(serde_json::from_value(beat).unwrap());
    let resp = crate::routes::sessions::beat(State(state.clone()), body).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn omp_names_the_session_it_was_copied_from_with_its_first_beat() {
    let rig = rig().await;
    let state = &rig.state;
    begins(state, Some(json!({"session_id": "s0", "kind": "way"}))).await;
    // Asked for, not read from the file: the row is on the disk a moment before kb goes by it.
    let mut from = origin(state, SID).await;
    for _ in 0..200 {
        if from.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        from = origin(state, SID).await;
    }
    let from = from.expect("a link");
    assert_eq!((from.kind, from.by), (LinkKind::Way, LinkBy::Tool));
    assert_eq!(from.session_id.as_deref(), Some("s0"));
}

#[tokio::test]
async fn a_beat_of_an_older_plugin_and_one_kb_cannot_read_make_no_link() {
    for came_from in [
        None,
        Some(json!("s0")),
        Some(json!({"session_id": "a b", "kind": "way"})),
        Some(json!({"session_id": "s0", "kind": "handover"})),
        Some(json!({"session_id": "s0", "kind": "new-word"})),
        Some(json!({"session_id": SID, "kind": "way"})),
    ] {
        let rig = rig().await;
        begins(&rig.state, came_from).await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(written(&rig.state).is_empty());
    }
}
