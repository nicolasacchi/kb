use axum::http::HeaderValue;
use serde_json::{json, Value};
use std::time::Duration;

use super::*;
use crate::middleware::IdentitySource;
use crate::terminal::when_done::tests::{arm, hears, rig, turn_settles, Rig, SID, TERM};
use kb_core::sessions::links::{fold_ledger, parse_ledger};

const TURN: &str = "t-0123456789ab";
const PRESS: &str = "press-0001";
const OTHER: &str = "beef5678";

fn headers(state: &KbHandles) -> HeaderMap {
    let mut h = HeaderMap::new();
    let origin = HeaderValue::from_str(&state.origin.parent_origin).unwrap();
    h.insert(header::ORIGIN, origin);
    h.insert("x-kb-intent", HeaderValue::from_static("terminal"));
    h
}

fn me() -> Extension<Identity> {
    Extension(Identity {
        user: "u".to_string(),
        source: IdentitySource::Loopback,
    })
}

async fn read(resp: Response<Body>) -> (u16, Value) {
    let status = resp.status().as_u16();
    let body = axum::body::to_bytes(resp.into_body(), 1 << 16).await;
    let body = serde_json::from_slice(&body.unwrap()).unwrap_or_default();
    (status, body)
}

async fn goes_back(state: &Arc<KbHandles>, press: &str) -> (u16, Value) {
    let body = json!({"session_id": SID, "turn_id": TURN, "request": press});
    let (at, body) = (Path(TERM.to_string()), body.to_string().into());
    read(go_back(State(state.clone()), me(), headers(state), at, body).await).await
}

async fn returns(state: &Arc<KbHandles>, to: &str, press: &str) -> (u16, Value) {
    let body = json!({"session_id": to, "request": press});
    let (at, body) = (Path(TERM.to_string()), body.to_string().into());
    read(go_to(State(state.clone()), me(), headers(state), at, body).await).await
}

async fn stands(state: &Arc<KbHandles>) -> Value {
    let at = Path(TERM.to_string());
    read(step(State(state.clone()), me(), headers(state), at).await)
        .await
        .1
}

async fn planned(state: &Arc<KbHandles>, turn: Option<&str>) -> Value {
    let query = Query(PlanQuery {
        session_id: SID.to_string(),
        turn_id: turn.map(str::to_string),
    });
    read(plan(State(state.clone()), me(), headers(state), query).await)
        .await
        .1
}

async fn launches(state: &Arc<KbHandles>, body: Value) -> (u16, Value) {
    let body = body.to_string().into();
    let resp = crate::routes::terms::launch(State(state.clone()), me(), headers(state), body);
    read(resp.await).await
}

fn acts(state: &KbHandles) -> Vec<LedgerRow> {
    let text = std::fs::read_to_string(state.paths.session_links_file()).unwrap_or_default();
    fold_ledger(&parse_ledger(&text).unwrap())
}

fn prompt(rig: &Rig, empty: Option<bool>) {
    let tmux = json!({"composer_empty": empty});
    let rows = json!({"terms": [{"id": TERM, "tmux": tmux}]});
    rig.answers("memory", &rows.to_string());
}

fn row(id: &str, resumed: Option<&str>, label: Option<&str>) -> Value {
    json!({"id": id, "harness": "omp", "cwd": "/w", "resume_sid": resumed, "label": label})
}

/// An omp session in its terminal whose last answer ended, on an empty prompt.
async fn idle() -> Rig {
    let rig = rig().await;
    rig.answers("ping", r#"{"capabilities":["ways"]}"#);
    rig.answers(
        "list",
        &json!([row(TERM, None, Some("Reader fonts"))]).to_string(),
    );
    rig.answers(
        "fs_tail",
        r#"{"inode":1,"size":0,"start_offset":0,"next_offset":0,"truncated_restart":false,"lines":""}"#,
    );
    rig.answers(
        "copy",
        r#"{"harness":"omp","session_id":"$to_sid","message_key":"m4","from_last_step":false,"reused":false}"#,
    );
    prompt(&rig, Some(true));
    hears(&rig.state, "start", json!({})).await;
    answers(&rig.state).await;
    rig
}

async fn answers(state: &Arc<KbHandles>) {
    hears(state, "prompt", json!({})).await;
    hears(state, "turn_end", json!({"background_known": true})).await;
    turn_settles(state);
}

/// The session `sid` begins in the terminal.
async fn begins(state: &Arc<KbHandles>, sid: &str) {
    beats(state, sid, "start", TERM, 7).await;
}

/// The program leaves the session `sid` for another one, which it says first.
async fn ends(state: &Arc<KbHandles>, sid: &str) {
    beats(state, sid, "end", TERM, 7).await;
}

async fn beats(state: &Arc<KbHandles>, sid: &str, event: &str, term: &str, pid: i64) {
    state.terminals.term_dir.insert(term, pid);
    let beat = json!({
        "session_id": sid, "harness": "omp", "event": event,
        "at": chrono::Utc::now().timestamp().to_string(), "term": term, "pid": pid,
        "detail": {},
    });
    let body = axum::Json(serde_json::from_value(beat).unwrap());
    let resp = crate::routes::sessions::beat(State(state.clone()), body).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

/// What the terminal's last change says once it stands at `want`.
async fn comes_to(state: &Arc<KbHandles>, want: &str) -> Value {
    let mut said = Value::Null;
    for _ in 0..200 {
        said = stands(state).await;
        if said["state"] == want {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(said["state"], want, "{said}");
    said
}

async fn swapped(rig: &Rig) -> Vec<Value> {
    for _ in 0..50 {
        if !rig.asked("swapped").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.asked("swapped")
}

#[tokio::test]
async fn going_back_is_done_when_the_copy_says_that_it_began() {
    let rig = idle().await;
    let state = &rig.state;
    let (status, said) = goes_back(state, PRESS).await;
    assert_eq!(status, 202, "{said}");
    assert_eq!(
        (&said["state"], &said["act"]),
        (&json!("planned"), &json!("back"))
    );
    assert_eq!(
        (&said["from_session_id"], &said["request"]),
        (&json!(SID), &json!(PRESS))
    );
    // Every page of this terminal can say at which message, also before it began.
    assert_eq!(
        (&said["turn_id"], &said["fresh"]),
        (&json!(TURN), &json!(true))
    );
    let to = said["session_id"].as_str().unwrap().to_string();

    // The same press again: one copy, one change of the terminal.
    let (status, again) = goes_back(state, PRESS).await;
    assert_eq!((status, &again["session_id"]), (202, &json!(to)));
    let copies = rig.asked("copy");
    assert_eq!(copies.len(), 1);
    assert_eq!(
        copies[0],
        json!({"op": "copy", "sid": SID, "to_sid": to, "before": TURN})
    );
    assert_eq!(
        rig.asked("swap"),
        [json!({"op": "swap", "id": TERM, "to_sid": to})]
    );
    // Nobody said that it began, so the terminal still resumes the earlier one.
    // One that is not in the terminal cannot say it for it.
    bound(state, &to, TERM).await;
    assert_eq!(stands(state).await["state"], "planned");
    assert!(rig.asked("swapped").is_empty());

    begins(state, &to).await;
    let said = comes_to(state, "opened").await;
    assert!(said.get("no").is_none(), "{said}");
    assert_eq!(
        swapped(&rig).await,
        [json!({"op": "swapped", "id": TERM, "to_sid": to})]
    );
    assert_eq!(said["turn_id"], TURN);
    assert_eq!(said["fresh"], true, "nothing was sent in it: {said}");
    beats(state, &to, "prompt", TERM, 7).await;
    assert_eq!(stands(state).await["fresh"], false);
    let acts = acts(state);
    assert_eq!(acts.len(), 1);
    assert_eq!(
        (acts[0].kind, acts[0].state),
        (LinkKind::Back, LinkState::Opened)
    );
    assert_eq!(acts[0].child.term.as_deref(), Some(TERM));
    assert_eq!(acts[0].left_at.message_key.as_deref(), Some("m4"));
    // It is the same terminal: nothing was started, named or closed.
    for op in ["launch", "set_meta", "kill", "paste", "enter"] {
        assert!(rig.asked(op).is_empty(), "{op}");
    }
}

#[tokio::test]
async fn another_session_is_a_failure_and_the_right_one_can_still_come() {
    let rig = idle().await;
    let state = &rig.state;
    let (_, said) = goes_back(state, PRESS).await;
    let to = said["session_id"].as_str().unwrap().to_string();
    begins(state, "s-other").await;
    let said = comes_to(state, "failed").await;
    assert_eq!(said["no"]["why"], "other-session");
    assert_eq!(said["no"]["words"], TermWayWhy::OtherSession.words());
    assert!(rig.asked("swapped").is_empty());

    begins(state, &to).await;
    comes_to(state, "opened").await;
    assert_eq!(swapped(&rig).await.len(), 1);
}

#[tokio::test]
async fn no_word_yet_is_waiting_and_after_a_while_it_takes_long() {
    let rig = idle().await;
    let state = &rig.state;
    goes_back(state, PRESS).await;
    let said = stands(state).await;
    assert_eq!(said["state"], "planned");
    assert!(said.get("no").is_none(), "{said}");
    let mut late = last_step(state, TERM).await.unwrap();
    late.at -= SLOW_SECS;
    let said = as_told(state, TERM, late).await.unwrap();
    assert_eq!(said.state, LinkState::Planned);
    assert_eq!(said.no.unwrap().why, TermWayWhy::Slow);
}

/// Each of these leaves the terminal and the disk as they are.
#[tokio::test]
async fn a_terminal_that_could_lose_something_is_not_touched() {
    for (what, why) in [
        ("works", "works"),
        ("asks", "asks"),
        ("background", "beside"),
        ("unknown", "beside-unknown"),
        ("queued", "queued"),
        ("text", "text"),
        ("unread", "unread"),
        ("twice", "open-twice"),
        ("pausing", "pausing"),
        ("old", "too-old"),
    ] {
        let rig = idle().await;
        let state = &rig.state;
        let mut held = None;
        match what {
            "works" => hears(state, "prompt", json!({})).await,
            "asks" => {
                hears(state, "prompt", json!({})).await;
                hears(state, "blocked", json!({"tool": "ask"})).await;
            }
            "background" | "unknown" => {
                hears(state, "prompt", json!({})).await;
                let detail = match what {
                    "unknown" => json!({}),
                    _ => json!({"background": {"agent": 1}, "background_known": true}),
                };
                hears(state, "turn_end", detail).await;
                turn_settles(state);
            }
            "queued" => {
                arm(state, "and now the tests").await;
            }
            "text" => prompt(&rig, Some(false)),
            "unread" => prompt(&rig, None),
            "twice" => {
                let rows = json!([row(TERM, None, None), row(OTHER, Some(SID), None)]);
                rig.answers("list", &rows.to_string());
            }
            "pausing" => {
                held = pause::try_busy(state, TERM);
                assert!(held.is_some());
            }
            _ => rig.answers("ping", r#"{"capabilities":[]}"#),
        }
        let (status, said) = goes_back(state, PRESS).await;
        assert_eq!(status, 409, "{what} {said}");
        assert_eq!(said["type"], ERR_NO_WAY);
        assert_eq!(said["reason"], why, "{what}");
        assert_eq!(
            planned(state, Some(TURN)).await["no_back"]["why"],
            why,
            "{what}"
        );
        assert!(
            rig.asked("copy").is_empty() && rig.asked("swap").is_empty(),
            "{what}"
        );
        assert!(acts(state).is_empty(), "{what}");
        drop(held);
    }
}

#[tokio::test]
async fn a_copy_that_was_refused_is_said_and_the_same_press_tries_again() {
    let rig = idle().await;
    let state = &rig.state;
    rig.refuses("copy", "copy:open_call");
    let (status, said) = goes_back(state, PRESS).await;
    assert_eq!((status, &said["reason"]), (409, &json!("open-call")));
    assert_eq!(said["detail"], TermWayWhy::OpenCall.words());
    assert!(rig.asked("swap").is_empty());
    assert_eq!(acts(state)[0].state, LinkState::Failed);

    rig.answers(
        "copy",
        r#"{"harness":"omp","session_id":"$to_sid","message_key":null,"from_last_step":false,"reused":true}"#,
    );
    // Text that came meanwhile: the copy waits for the next press.
    rig.refuses("swap", "way:text");
    let (_, said) = goes_back(state, PRESS).await;
    assert_eq!(said["reason"], "text");
    rig.answers("swap", "{}");
    assert_eq!(goes_back(state, "press-0002").await.0, 202);
    let ids: Vec<Value> = rig
        .asked("copy")
        .iter()
        .map(|c| c["to_sid"].clone())
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(ids.iter().all(|id| *id == ids[0]), "one copy: {ids:?}");
}

#[tokio::test]
async fn the_earlier_way_opens_again_unless_another_terminal_has_it() {
    let rig = idle().await;
    let state = &rig.state;
    let (_, said) = goes_back(state, PRESS).await;
    let to = said["session_id"].as_str().unwrap().to_string();
    ends(state, SID).await;
    begins(state, &to).await;
    comes_to(state, "opened").await;
    let links = acts(state).len();

    let rows = json!([
        row(TERM, None, None),
        row(OTHER, Some(SID), Some("Reader fonts"))
    ]);
    rig.answers("list", &rows.to_string());
    let (status, said) = returns(state, SID, "press-0002").await;
    assert_eq!((status, &said["reason"]), (409, &json!("open-elsewhere")));
    assert_eq!(
        said["detail"],
        "The earlier way is open in \"Reader fonts\"."
    );
    assert_eq!(said["term"], OTHER);
    assert_eq!(rig.asked("swap").len(), 1);

    rig.answers("list", &json!([row(TERM, None, None)]).to_string());
    // A conversation that is no way of this one is never opened here.
    assert_eq!(returns(state, "s-strange", "press-0003").await.0, 400);
    let (status, said) = returns(state, SID, "press-0002").await;
    assert_eq!((status, &said["act"]), (202, &json!("return")), "{said}");
    assert_eq!(returns(state, SID, "press-0002").await.0, 202);
    assert_eq!(rig.asked("swap").len(), 2);
    assert_eq!(rig.asked("swap")[1]["to_sid"], SID);
    ends(state, &to).await;
    begins(state, SID).await;
    let said = comes_to(state, "opened").await;
    assert_eq!(said["act"], "return");
    assert!(said.get("turn_id").is_none(), "{said}");
    assert_eq!(acts(state).len(), links, "a return is no link");
    assert_eq!(rig.asked("copy").len(), 1);
}

/// `sid` is the session of an omp at `place`, as the runner says it.
fn holds(rig: &Rig, sid: &str, place: &str) {
    let holder = json!({"harness": "omp", "session_id": sid, "pid": 9, "place": place});
    let holders = json!({ "holders": [holder] });
    rig.answers("session_holders", &holders.to_string());
}

#[tokio::test]
async fn the_earlier_way_is_not_opened_while_a_program_outside_has_it() {
    let rig = idle().await;
    let state = &rig.state;
    let (_, said) = goes_back(state, PRESS).await;
    let to = said["session_id"].as_str().unwrap().to_string();
    ends(state, SID).await;
    begins(state, &to).await;
    comes_to(state, "opened").await;
    holds(&rig, SID, "outside");
    let (status, said) = returns(state, SID, "press-0002").await;
    assert_eq!((status, &said["reason"]), (409, &json!("open-elsewhere")));
    assert_eq!(
        said["detail"],
        "The earlier way still runs outside kb. End it there first."
    );
    assert_eq!(rig.asked("swap").len(), 1);

    // It is this terminal's own program that is not clear yet.
    let own = json!({"harness": "omp", "pid": 7, "place": "inside", "may_hold": [SID, to]});
    let own = json!({ "holders": [], "unclear": [own] });
    rig.answers("session_holders", &own.to_string());
    assert_eq!(returns(state, SID, "press-0002").await.0, 202);

    // Until it says that it began, a start of that session is a second program.
    let start = json!({"harness": "omp", "cwd": "/w", "resume_sid": SID});
    let (status, said) = launches(state, start).await;
    assert_eq!(
        (status, &said["type"]),
        (409, &json!(holders::ERR_SESSION_RUNNING)),
        "{said}"
    );
    assert!(rig.asked("launch").is_empty());
}

#[tokio::test]
async fn another_way_starts_although_its_conversation_runs_and_never_takes_a_copy_in_use() {
    let rig = idle().await;
    let state = &rig.state;
    // The conversation is in its terminal, and what else runs is not clear.
    let holder = json!({"harness": "omp", "session_id": SID, "pid": 7, "place": "inside"});
    let any = json!({"harness": "omp", "pid": 8, "place": "unknown", "may_hold": []});
    let answer = json!({ "holders": [holder], "unclear": [any] });
    rig.answers("session_holders", &answer.to_string());
    rig.answers("launch", &json!({ "id": OTHER }).to_string());
    let body = |press: &str| {
        let from = json!({"session_id": SID, "turn_id": TURN, "request": press});
        json!({"harness": "omp", "way_from": from})
    };
    let (status, said) = launches(state, body(PRESS)).await;
    assert_eq!(status, 201, "{said}");
    let first = copy_id(LinkKind::Way, SID, Some(TURN), PRESS, 0);
    assert_eq!(said["way"]["session_id"], first.as_str());

    // Somebody opened that copy outside of kb: the next press makes its own.
    let rig = idle().await;
    let state = &rig.state;
    rig.answers("launch", &json!({ "id": OTHER }).to_string());
    holds(&rig, &first, "outside");
    let (status, said) = launches(state, body("press-0002")).await;
    assert_eq!(status, 201, "{said}");
    let second = copy_id(LinkKind::Way, SID, Some(TURN), PRESS, 1);
    assert_eq!(said["way"]["session_id"], second.as_str());
}

#[tokio::test]
async fn an_earlier_way_whose_file_is_gone_is_said() {
    let rig = idle().await;
    let state = &rig.state;
    let (_, said) = goes_back(state, PRESS).await;
    let to = said["session_id"].as_str().unwrap().to_string();
    begins(state, &to).await;
    comes_to(state, "opened").await;
    rig.refuses("fs_tail", "not-found");
    let (status, said) = returns(state, SID, "press-0002").await;
    assert_eq!((status, &said["reason"]), (409, &json!("no-earlier-file")));
}

#[tokio::test]
async fn another_way_starts_one_terminal_and_makes_one_copy() {
    let rig = idle().await;
    let state = &rig.state;
    rig.answers(
        "launch",
        &format!("{{\"id\":\"{OTHER}\",\"cols\":80,\"rows\":24}}"),
    );
    // Text on the prompt of the first one does not stop it.
    prompt(&rig, Some(false));
    let ask = |press: &str| {
        json!({"harness": "omp", "way_from": {
            "session_id": SID, "turn_id": TURN, "request": press,
        }})
    };
    let (status, said) = launches(state, ask(PRESS)).await;
    assert_eq!((status, &said["id"]), (201, &json!(OTHER)), "{said}");
    let child = said["way"]["session_id"].as_str().unwrap().to_string();
    assert_eq!(said["way"]["again"], false);
    let started = rig.asked("launch");
    assert_eq!(
        (&started[0]["resume_sid"], &started[0]["cwd"]),
        (&json!(child), &json!("/w"))
    );
    let named = rig.asked("set_meta");
    assert_eq!(
        (&named[0]["id"], &named[0]["label"]),
        (&json!(OTHER), &json!("Reader fonts, way 2"))
    );

    let (status, again) = launches(state, ask(PRESS)).await;
    assert_eq!((status, &again["id"]), (200, &json!(OTHER)));
    assert_eq!(again["way"]["again"], true);
    // The first terminal is not touched, and it is one act.
    assert_eq!((rig.asked("launch").len(), rig.asked("copy").len()), (1, 1));
    assert!(rig.asked("swap").is_empty());
    let acts = acts(state);
    assert_eq!(acts.len(), 1);
    assert_eq!(
        (acts[0].kind, acts[0].child.term.as_deref()),
        (LinkKind::Way, Some(OTHER))
    );
}

/// The page lost the answer, and kb did not get to write the terminal down.
#[tokio::test]
async fn a_way_that_runs_already_is_not_started_again() {
    let rig = idle().await;
    let state = &rig.state;
    let copy = copy_id(LinkKind::Way, SID, Some(TURN), PRESS, 0);
    let rows = json!([row(TERM, None, None), row(OTHER, Some(&copy), None)]);
    rig.answers("list", &rows.to_string());
    let ask = json!({"harness": "omp", "way_from": {
        "session_id": SID, "turn_id": TURN, "request": PRESS,
    }});
    let (status, said) = launches(state, ask).await;
    assert_eq!((status, &said["id"]), (200, &json!(OTHER)), "{said}");
    assert_eq!(said["way"]["session_id"], json!(copy));
    assert!(rig.asked("launch").is_empty() && rig.asked("copy").is_empty());
}

/// Its new session has no name before it begins, so any one is the right one.
#[tokio::test]
async fn the_same_press_at_the_first_message_starts_one_terminal() {
    let rig = idle().await;
    let state = &rig.state;
    rig.refuses("copy", "copy:first_message");
    rig.answers("launch", &format!("{{\"id\":\"{OTHER}\"}}"));
    let ask = json!({"harness": "omp", "way_from": {
        "session_id": SID, "turn_id": TURN, "request": PRESS,
    }});
    let (status, said) = launches(state, ask.clone()).await;
    assert_eq!((status, &said["id"]), (201, &json!(OTHER)), "{said}");
    assert!(said["way"].get("session_id").is_none(), "{said}");
    assert!(rig.asked("launch")[0]["resume_sid"].is_null());

    beats(state, "s-new", "start", OTHER, 8).await;
    bound(state, "s-new", OTHER).await;
    // Every page of the new terminal can say where it starts, and that nothing was sent.
    let at = Path(OTHER.to_string());
    let told = read(step(State(state.clone()), me(), headers(state), at).await).await;
    assert_eq!(told.0, 200, "{}", told.1);
    assert_eq!(
        (&told.1["session_id"], &told.1["turn_id"], &told.1["fresh"]),
        (&json!("s-new"), &json!(TURN), &json!(true))
    );
    let (status, again) = launches(state, ask).await;
    assert_eq!((status, &again["id"]), (200, &json!(OTHER)), "{again}");
    assert_eq!(rig.asked("launch").len(), 1);
}

#[tokio::test]
async fn a_launch_that_failed_leaves_no_way_waiting() {
    let rig = idle().await;
    let state = &rig.state;
    rig.refuses("launch", "bad-cwd");
    let ask = json!({"harness": "omp", "way_from": {
        "session_id": SID, "turn_id": TURN, "request": PRESS,
    }});
    let (status, said) = launches(state, ask.clone()).await;
    assert_eq!((status, &said["reason"]), (409, &json!("no-folder")));
    assert_eq!(acts(state)[0].state, LinkState::Failed);
    rig.answers("launch", &format!("{{\"id\":\"{OTHER}\"}}"));
    assert_eq!(launches(state, ask).await.0, 201);
    assert_eq!(
        rig.asked("copy")[0]["to_sid"],
        rig.asked("copy")[1]["to_sid"]
    );
}

#[tokio::test]
async fn the_end_of_a_conversation_is_copied_only_when_it_stopped() {
    let rig = idle().await;
    let state = &rig.state;
    assert!(planned(state, None).await.get("no_way").is_none());
    hears(state, "prompt", json!({})).await;
    let said = planned(state, None).await;
    assert_eq!(
        (&said["no_way"]["why"], &said["works"]),
        (&json!("works-now"), &json!(true))
    );
    let at_end = json!({"harness": "omp", "way_from": {"session_id": SID, "request": PRESS}});
    let (status, said) = launches(state, at_end).await;
    assert_eq!((status, &said["reason"]), (409, &json!("works-now")));
    assert!(rig.asked("copy").is_empty());
    // At a message it is possible meanwhile.
    assert!(planned(state, Some(TURN)).await.get("no_way").is_none());
}

#[tokio::test]
async fn a_launch_takes_one_beginning_and_a_whole_request() {
    let rig = idle().await;
    let state = &rig.state;
    let from = json!({"session_id": SID, "turn_id": TURN, "request": PRESS});
    for (key, value) in [
        ("resume_sid", json!("s0")),
        ("started_from", json!("s0")),
        ("model", json!("m")),
        ("harness", json!("claude")),
        ("harness", json!("codex")),
        ("way_from", json!({"session_id": SID, "turn_id": TURN})),
        (
            "way_from",
            json!({"session_id": SID, "turn_id": "7", "request": PRESS}),
        ),
        (
            "way_from",
            json!({"session_id": SID, "turn_id": TURN, "request": "a b c d e"}),
        ),
    ] {
        let mut body = json!({"harness": "omp", "way_from": from});
        body[key] = value;
        assert_eq!(launches(state, body).await.0, 400, "{key}");
    }
    assert!(rig.asked("copy").is_empty() && rig.asked("launch").is_empty());
}

#[test]
fn one_place_has_one_copy_until_it_was_opened() {
    let id =
        |turn: Option<&str>, press: &str, nth: u32| copy_id(LinkKind::Way, SID, turn, press, nth);
    let first = id(Some(TURN), "a", 0);
    assert_eq!(first, id(Some(TURN), "b", 0));
    assert_ne!(first, id(Some(TURN), "a", 1));
    assert_ne!(first, copy_id(LinkKind::Back, SID, Some(TURN), "a", 0));
    // The end moves on.
    assert_ne!(id(None, "a", 0), id(None, "b", 0));
    let parts: Vec<usize> = first.split('-').map(str::len).collect();
    assert_eq!(parts, [8, 4, 4, 4, 12]);
    assert_eq!(&first[14..15], "4");
}

#[test]
fn a_way_of_a_way_has_no_name_that_grows() {
    assert_eq!(way_name("Reader fonts", 2), "Reader fonts, way 2");
    assert_eq!(way_name("Reader fonts, way 2", 3), "Reader fonts, way 3");
    assert_eq!(way_name("On the way home", 2), "On the way home, way 2");
}

/// Claude sends no word when he stops it with Escape: its own file has it.
#[tokio::test]
async fn an_answer_that_was_stopped_is_over() {
    let rig = idle().await;
    let (mut row, live, _) = {
        let live = &rig.state.live_registry;
        live.session_for_term(TERM, now_unix()).unwrap()
    };
    row.harness = "claude".to_string();
    let stopped = concat!(
        r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"go"}}"#,
        "\n",
        r#"{"type":"user","uuid":"u2","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        "\n"
    );
    let open = stopped.lines().next().unwrap();
    let turn = |file: Option<&str>| turn_of(Stands::Works, true, LiveState::Working, &row, file);
    let over = Turn::Over {
        beside: Some(false),
        stopped: true,
    };
    assert_eq!(turn(Some(stopped)), over);
    assert_eq!(turn(Some(open)), Turn::Works);
    // One that ended is not said to be stopped while its end settles, and one
    // that was stopped is, also when kb heard nothing since it started.
    let ended = r#"{"type":"assistant","uuid":"a1","message":{"stop_reason":"end_turn"}}"#;
    let whole = Turn::Over {
        beside: Some(false),
        stopped: false,
    };
    assert_eq!(turn(Some(ended)), whole);
    let unheard = turn_of(Stands::Unheard, false, live, &row, Some(stopped));
    assert_eq!(unheard, over);
    assert_eq!(turn(None), Turn::Works);
    let unheard = turn_of(Stands::Unheard, false, live, &row, None);
    let unknown = Turn::Over {
        beside: None,
        stopped: false,
    };
    assert_eq!(unheard, unknown);
}
