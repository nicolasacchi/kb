use std::collections::HashSet;

use axum::http::{header, HeaderValue};
use kb_core::terminal_pause::ledger::{Kind, Row};
use kb_core::terminal_pause::open::{Boot, OpenSet, OpenTerm};
use kb_core::terminal_pause::wire::{TermEndReason, TermEndedBy};
use serde_json::{json, Value};

use super::restart::{
    begin, cut_short, go_on, had_something_running, heard, keep, open_line, put_away, reopen,
    set_auto, tell_all, TEXT,
};
use super::*;
use crate::middleware::IdentitySource;
use crate::terminal::go_on::tests::{is_due, passes};
use crate::terminal::open_terms;
use crate::terminal::pause::now_unix;
use crate::terminal::when_done::tests::{beat, rig, Rig, SID, TERM};

const OTHER: &str = "bbbb2222";
/// How long ago the machine was seen last.
const STOPPED: i64 = 90;

fn time(ago: i64) -> String {
    let at = chrono::Utc::now() - chrono::Duration::seconds(ago);
    at.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn he_says(ago: i64, text: &str) -> Value {
    json!({"type": "user", "uuid": format!("u{ago}"), "timestamp": time(ago),
        "message": {"role": "user", "content": text}})
}

fn it_runs(ago: i64, command: &str) -> Value {
    json!({"type": "assistant", "uuid": format!("a{ago}"), "timestamp": time(ago),
        "message": {"role": "assistant", "stop_reason": "tool_use", "content": [
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": command}}]}})
}

fn it_ends(ago: i64, text: &str) -> Value {
    json!({"type": "assistant", "uuid": format!("a{ago}"), "timestamp": time(ago),
        "message": {"role": "assistant", "stop_reason": "end_turn", "content": [
            {"type": "text", "text": text}]}})
}

fn has_said(rig: &Rig, records: &[Value]) {
    let lines: String = records.iter().map(|r| format!("{r}\n")).collect();
    let n = lines.len();
    let data = json!({"inode": 1, "size": n, "start_offset": 0, "next_offset": n,
        "truncated_restart": false, "lines": lines});
    rig.answers("fs_tail", &data.to_string());
}

fn term(id: &str, sid: &str) -> OpenTerm {
    OpenTerm {
        id: id.to_string(),
        harness: Some("claude".to_string()),
        cwd: Some("/w".to_string()),
        session_id: Some(sid.to_string()),
        mem: Some(700_000_000),
        bound: true,
        ..OpenTerm::default()
    }
}

/// The machine restarted, and `terms` ran when it stopped.
async fn restarted(terms: Vec<OpenTerm>, records: &[Value]) -> Rig {
    let rig = rig().await;
    goes_down(&rig, terms, records).await;
    rig
}

async fn goes_down(rig: &Rig, terms: Vec<OpenTerm>, records: &[Value]) {
    has_said(rig, records);
    rig.answers("ping", r#"{"pong":true}"#);
    rig.answers("list", "[]");
    rig.answers("memory", r#"{"terms":[]}"#);
    let t = now_unix();
    let mut note = OpenSet::new("another-boot", t - STOPPED, terms);
    note.stopped_unix = Some(t - STOPPED);
    note.store(&rig.state.paths).unwrap();
    open_terms::tick(&rig.state, t).await;
    keep(&rig.state).await;
}

/// Both were in the middle of a turn.
async fn two_at_work() -> Rig {
    let rig = rig().await;
    two_go_down(&rig).await;
    rig
}

async fn two_go_down(rig: &Rig) {
    let both = vec![term(TERM, SID), term(OTHER, "s2")];
    let said = [he_says(300, "Build it"), it_runs(290, "npm test")];
    goes_down(rig, both, &said).await;
}

fn runs(rig: &Rig, rows: &[(&str, bool)]) {
    let row = |(id, dead): &(&str, bool)| json!({"id": id, "harness": "claude", "cwd": "/w", "pane_dead": dead});
    rig.answers(
        "list",
        &json!(rows.iter().map(row).collect::<Vec<_>>()).to_string(),
    );
}

/// The prompt of [`TERM`], as the runner reads its screen.
fn prompt(rig: &Rig, empty: Option<bool>) {
    let rows = json!({"terms": [{"id": TERM, "tmux": {"composer_empty": empty}}]});
    rig.answers("memory", &rows.to_string());
}

async fn row_of(rig: &Rig, id: &str) -> TermRestartRow {
    let round = answer(&rig.state).await.round.expect("a round");
    round.rows.into_iter().find(|r| r.id == id).expect(id)
}

fn launched(rig: &Rig) -> Vec<String> {
    let asked = rig.asked("launch");
    let ids = asked.iter().map(|r| r["id"].as_str().unwrap().to_string());
    ids.collect()
}

/// [`TERM`] is open again, and its agent has settled.
async fn back() -> Rig {
    let rig = two_at_work().await;
    runs(&rig, &[(TERM, false), (OTHER, true)]);
    beat(&rig.state, SID, "turn_end");
    reopen(&rig.state, None, None, false).await;
    open_line(&rig.state).await;
    prompt(&rig, Some(true));
    // The beat came at this second.
    tokio::time::sleep(std::time::Duration::from_millis(3_100)).await;
    rig
}

#[tokio::test]
async fn a_restart_says_how_each_stood_and_starts_nothing() {
    let rig = two_at_work().await;
    let said = answer(&rig.state).await;
    assert!(!said.auto && !said.alone, "the switch is off at first");
    let round = said.round.unwrap();
    assert_eq!(round.mem_bytes, Some(1_400_000_000));
    assert!(round.stopped_unix.is_some() && round.run.is_none());
    for row in &round.rows {
        assert_eq!(row.step, TermRestartStep::Closed);
        assert_eq!(row.was, Some(TermRestartWas::Working));
        let line = TermRestartLine::Tool {
            tool: "Bash".to_string(),
            text: "npm test".to_string(),
        };
        assert_eq!(row.line, Some(line));
        assert!(!row.go_on, "it is closed");
    }
    assert!(launched(&rig).is_empty());
    assert_eq!(rig.state.terminals.restart.rev(), Some(said.rev));
    assert_eq!(had_something_running(&rig.state), 2);
    // No text on the disk.
    let file = std::fs::read_to_string(rig.state.paths.term_restart_file()).unwrap();
    assert!(file.contains(TERM));
    assert!(!file.contains("npm test") && !file.contains("Build it"));
}

#[tokio::test]
async fn what_came_after_the_stop_does_not_change_how_it_stood() {
    let records = [
        he_says(300, "Build it"),
        it_runs(290, "npm test"),
        it_ends(10, "All green."),
    ];
    let rig = restarted(vec![term(TERM, SID)], &records).await;
    assert_eq!(row_of(&rig, TERM).await.was, Some(TermRestartWas::Working));
    let said = rig.state.terminals.restart.words(TERM).unwrap();
    assert_eq!(said.answer, None);
}

/// The id a terminal was started with is not proof of what ran in it.
#[tokio::test]
async fn without_a_verified_session_no_text_is_read() {
    let unbound = OpenTerm {
        bound: false,
        beside: true,
        ..term(TERM, SID)
    };
    let rig = restarted(vec![unbound], &[he_says(300, "Build it")]).await;
    let row = row_of(&rig, TERM).await;
    assert_eq!((row.was, row.line), (Some(TermRestartWas::Command), None));
    assert!(rig.asked("fs_tail").is_empty());
}

#[tokio::test]
async fn all_come_back_one_after_the_other_and_each_starts_once() {
    let rig = two_at_work().await;
    runs(&rig, &[(TERM, false), (OTHER, true)]);
    beat(&rig.state, SID, "start");
    let one = [OTHER.to_string()];
    reopen(&rig.state, Some(&one), None, false).await;
    assert_eq!(row_of(&rig, OTHER).await.step, TermRestartStep::Queued);
    reopen(&rig.state, None, None, false).await;
    reopen(&rig.state, None, None, false).await;
    let round = answer(&rig.state).await.round.unwrap();
    assert_eq!(round.run, Some(TermRestartRun { n: 1, of: 2 }));
    open_line(&rig.state).await;
    assert_eq!(launched(&rig), [OTHER, TERM], "as he pressed");
    let row = row_of(&rig, TERM).await;
    assert_eq!((row.step, row.go_on), (TermRestartStep::Open, true));
    let row = row_of(&rig, OTHER).await;
    assert_eq!(row.why, Some(TermRestartWhy::Program), "it ended at once");
    // What is open is not opened again, what failed only when he names it.
    reopen(&rig.state, None, None, false).await;
    open_line(&rig.state).await;
    assert_eq!(launched(&rig).len(), 2);
    assert!(!pause::view(&rig.state).get(TERM).unwrap().is_ended());
}

#[tokio::test]
async fn it_stops_when_memory_is_short_but_for_the_first_he_presses() {
    let rig = two_at_work().await;
    runs(&rig, &[(TERM, false), (OTHER, false)]);
    beat(&rig.state, SID, "start");
    let host = json!({"mem_available_bytes": 1, "mem_total_bytes": 32_000_000_000u64,
        "swap_total_bytes": 8_000_000_000u64, "swap_free_bytes": 1,
        "user_slice": {"some_avg10": 99.0, "full_avg10": 99.0}});
    rig.answers("memory", &json!({"host": host, "terms": []}).to_string());
    reopen(&rig.state, Some(&[TERM.into(), OTHER.into()]), None, false).await;
    open_line(&rig.state).await;
    assert_eq!(launched(&rig), [TERM]);
    let round = answer(&rig.state).await.round.unwrap();
    assert!(round.low && round.run.is_none());
    assert_eq!(row_of(&rig, OTHER).await.step, TermRestartStep::Closed);
}

#[tokio::test]
async fn it_is_told_to_go_on_once_and_only_when_he_presses() {
    let rig = back().await;
    keep(&rig.state).await;
    tell_all(&rig.state).await;
    assert!(rig.sent().is_empty(), "never by itself");
    go_on(&rig.state, None).await;
    go_on(&rig.state, None).await;
    tell_all(&rig.state).await;
    tell_all(&rig.state).await;
    assert_eq!(rig.sent(), [format!("{TEXT}!")]);
    let row = row_of(&rig, TERM).await;
    assert_eq!((row.told, row.go_on), (Some(TermRestartTold::Sent), false));
    go_on(&rig.state, Some(&[TERM.to_string()])).await;
    tell_all(&rig.state).await;
    assert_eq!(rig.sent().len(), 1);
}

#[tokio::test]
async fn nothing_is_typed_into_a_menu_or_an_unknown_screen() {
    let rig = back().await;
    for empty in [Some(false), None] {
        prompt(&rig, empty);
        go_on(&rig.state, None).await;
        tell_all(&rig.state).await;
        assert_eq!(row_of(&rig, TERM).await.told, Some(TermRestartTold::Queued));
    }
    assert!(rig.sent().is_empty());
}

#[tokio::test]
async fn one_that_goes_on_already_is_not_told() {
    let rig = back().await;
    let old = now_unix() - 600;
    heard(&rig.state, TERM, "tool", old);
    keep(&rig.state).await;
    assert!(row_of(&rig, TERM).await.go_on, "that was before");
    go_on(&rig.state, None).await;
    heard(&rig.state, TERM, "prompt", now_unix() + 1);
    tell_all(&rig.state).await;
    keep(&rig.state).await;
    let row = row_of(&rig, TERM).await;
    assert_eq!((row.told, row.went_on, row.go_on), (None, true, false));
    assert!(rig.sent().is_empty());
}

/// kb could not say whether the text arrived, and then its agent works.
#[tokio::test]
async fn one_that_was_not_told_for_sure_and_works_went_on() {
    let rig = back().await;
    let mut doc = rig.state.terminals.restart.doc();
    let item = doc.open_round_mut().unwrap().item_mut(TERM).unwrap();
    item.told = Some(TermRestartTold::Unsure);
    rig.state.terminals.restart.set_doc(doc);
    heard(&rig.state, TERM, "prompt", now_unix() + 1);
    keep(&rig.state).await;
    let row = row_of(&rig, TERM).await;
    assert_eq!((row.told, row.went_on, row.go_on), (None, true, false));
}

/// The machine went down a moment after the start, before the note had it.
#[tokio::test]
async fn one_that_took_the_machine_down_is_still_his_to_open() {
    let rig = back().await;
    let state = &rig.state;
    let now = now_unix();
    let next = Boot {
        id: "the-next-boot".to_string(),
        at_unix: Some(now),
    };
    // The other one ended at its start.
    let none = HashSet::from([OTHER.to_string()]);
    let ended = |note: OpenSet, held: HashSet<String>| {
        let next = next.clone();
        async move {
            let rows = cut_short(state, &note, &next, &held, now).await;
            rows.into_iter().map(|r| r.term).collect::<Vec<_>>()
        }
    };
    let before = OpenSet::new("this-boot", now - 30, Vec::new());
    // The note has it, it runs, or the note is from long after it ended.
    let named = OpenSet::new("this-boot", now - 30, vec![term(TERM, SID)]);
    assert!(ended(named, none.clone()).await.is_empty());
    let held = HashSet::from([TERM.to_string(), OTHER.to_string()]);
    assert!(ended(before.clone(), held).await.is_empty());
    let later = OpenSet::new("this-boot", now + 300, Vec::new());
    assert!(ended(later, none.clone()).await.is_empty());

    let rows = cut_short(state, &before, &next, &none, now).await;
    let cut: Vec<String> = rows.iter().map(|r| r.term.clone()).collect();
    assert_eq!(cut, [TERM]);
    begin(state, &before, &next, None, &[], &cut, now).await;
    for row in rows {
        pause::append(state, row).await.unwrap();
    }
    let row = row_of(&rig, TERM).await;
    assert_eq!(row.step, TermRestartStep::Closed);
    assert_eq!(row.was, Some(TermRestartWas::Working));
    let end = pause::view(state).get(TERM).unwrap().ended_wire().unwrap();
    assert!(end.reason == TermEndReason::HostRestart && end.resume.available);
}

#[tokio::test]
async fn one_that_ends_again_is_not_said_to_be_open() {
    let rig = back().await;
    let state = &rig.state;
    // The one whose program ended at once: an older list still says it runs.
    let all = r#"[{"id": "ID", "harness": "claude", "cwd": "/w", "pane_dead": false}]"#;
    let list = serde_json::from_str(&all.replace("ID", OTHER)).unwrap();
    open_terms::note_list(state, &list, now_unix());
    keep(state).await;
    let row = row_of(&rig, OTHER).await;
    assert_eq!(row.why, Some(TermRestartWhy::Program));
    assert_eq!(row_of(&rig, TERM).await.step, TermRestartStep::Open);

    let mut end = Row::new(Kind::EndedSeen, TERM, now_unix());
    end.reason = Some(TermEndReason::Unknown);
    end.end_at = Some(now_unix() + 1);
    pause::append(state, end).await.unwrap();
    keep(state).await;
    let row = row_of(&rig, TERM).await;
    assert_eq!(row.why, Some(TermRestartWhy::Ended));
    assert!(!row.go_on, "nobody is there to tell");
    // Not with "all": he may have ended it himself.
    reopen(state, None, None, false).await;
    assert_eq!(row_of(&rig, TERM).await.step, TermRestartStep::Failed);
}

#[tokio::test]
async fn a_wait_for_the_end_of_a_limit_outlives_the_restart() {
    let rig = two_at_work().await;
    let state = &rig.state;
    is_due(state);
    assert!(state.terminals.go_on.waits_for(TERM));
    passes(state).await;
    assert!(
        state.terminals.go_on.waits_for(TERM),
        "it is closed, not ended"
    );
    runs(&rig, &[(TERM, false)]);
    beat(state, SID, "start");
    reopen(state, Some(&[TERM.to_string()]), None, false).await;
    open_line(state).await;
    assert!(!row_of(&rig, TERM).await.go_on, "it has its own order");
    go_on(state, None).await;
    tell_all(state).await;
    assert!(rig.sent().is_empty());
    passes(state).await;
    assert_eq!(rig.sent(), ["Continue where you stopped.!"]);
}

#[tokio::test]
async fn by_itself_it_begins_once_and_only_with_the_switch_on() {
    let rig = two_at_work().await;
    reopen(&rig.state, None, None, true).await;
    let row = row_of(&rig, TERM).await;
    assert_eq!(row.step, TermRestartStep::Closed, "the switch is off");
    // On for the next time: what stands there now is still his to open.
    assert!(set_auto(&rig.state, true).await);
    assert!(!answer(&rig.state).await.alone);

    let rig = self::rig().await;
    assert!(set_auto(&rig.state, true).await);
    two_go_down(&rig).await;
    assert!(answer(&rig.state).await.alone);
    reopen(&rig.state, None, None, true).await;
    let said = answer(&rig.state).await;
    assert!(said.auto && !said.alone, "once");
    assert_eq!(row_of(&rig, TERM).await.step, TermRestartStep::Queued);
    // On record: his switch, not his press.
    runs(&rig, &[(TERM, false), (OTHER, true)]);
    beat(&rig.state, SID, "start");
    open_line(&rig.state).await;
    let ledger = pause::ledger(&rig.state).await.unwrap();
    let rows = ledger.read_rows().unwrap();
    let resumed = rows
        .iter()
        .find(|r| r.kind == kb_core::terminal_pause::ledger::Kind::Resume);
    assert_eq!(resumed.unwrap().by, Some(TermEndedBy::Policy));
}

#[tokio::test]
async fn put_away_it_starts_nothing_and_each_can_still_be_opened() {
    let rig = two_at_work().await;
    reopen(&rig.state, None, None, false).await;
    put_away(&rig.state).await;
    open_line(&rig.state).await;
    assert!(launched(&rig).is_empty());
    assert!(answer(&rig.state).await.round.is_none());
    assert_eq!(rig.state.terminals.restart.rev(), None);
    let ended = pause::view(&rig.state).get(TERM).unwrap().ended_wire();
    let ended = ended.unwrap();
    assert!(ended.reason == TermEndReason::HostRestart && ended.resume.available);
}

#[tokio::test]
async fn the_opened_row_says_what_is_known_and_leaves_out_the_rest() {
    let rig = two_at_work().await;
    rig.answers("place", r#"{"main":"/w","root":"/w","branch":"fix/login"}"#);
    rig.answers("changed", r#"{"files":4}"#);
    rig.refuses("fs_agents", "not-found");
    let headers = |state: &KbHandles| {
        let mut h = HeaderMap::new();
        let origin = HeaderValue::from_str(&state.origin.parent_origin).unwrap();
        h.insert(header::ORIGIN, origin);
        h.insert("x-kb-intent", HeaderValue::from_static("terminal"));
        h
    };
    let ask = |id: &str, h: HeaderMap| {
        let me = Extension(Identity {
            user: "u".to_string(),
            source: IdentitySource::Loopback,
        });
        details(State(rig.state.clone()), me, h, Path(id.to_string()))
    };
    let resp = ask(TERM, headers(&rig.state)).await;
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
    let body = axum::body::to_bytes(resp.into_body(), 1 << 16)
        .await
        .unwrap();
    let said: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(said["prompt"], "Build it");
    assert_eq!(said["tool"], json!({"tool": "Bash", "text": "npm test"}));
    assert_eq!(
        (&said["branch"], &said["changed"]),
        (&json!("fix/login"), &json!(4))
    );
    assert_eq!(said["session_id"], SID);
    let keys: HashSet<&str> = said.as_object().unwrap().keys().map(|k| &**k).collect();
    assert!(!keys.contains("answer") && !keys.contains("command"));
    // An older runner has no count, and the row has no line for it.
    rig.refuses("changed", "bad-request");
    let body = ask(TERM, headers(&rig.state)).await.into_body();
    let body = axum::body::to_bytes(body, 1 << 16).await.unwrap();
    let said: Value = serde_json::from_slice(&body).unwrap();
    assert!(said.get("changed").is_none());
    assert_eq!(ask("cccc3333", headers(&rig.state)).await.status(), 404);
    assert_eq!(ask(TERM, HeaderMap::new()).await.status(), 403);
}

#[test]
fn a_row_says_one_sentence() {
    let of = first_sentence;
    assert_eq!(
        of("The text is ready. It has 90 words."),
        "The text is ready."
    );
    assert_eq!(of("\n  Version 1.2 is out\nmore"), "Version 1.2 is out");
    assert_eq!(of(""), "");
}
