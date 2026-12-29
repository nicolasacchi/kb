//! BPH-S1: the shared runner.sock pause golden (`tests/fixtures/runner-pause-v1.json`).
//! The daemon's twin test reads the same file; every case this side
//! serialises or parses is pinned here.

use kb_term::runner::discovery::SessionEntry;
use kb_term::runner::{PauseAbort, RunnerError};
use kb_term::wire::{EndedRow, MemoryReport, Request, Response, SessionInfo, RUNNER_CAPABILITIES};
use serde_json::Value;

fn fixture() -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/runner-pause-v1.json");
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
    serde_json::from_str(&raw).expect("fixture is JSON")
}

fn cases() -> Vec<Value> {
    fixture()["cases"].as_array().expect("cases").clone()
}

fn name(c: &Value) -> &str {
    c["name"].as_str().expect("name")
}

fn of_kind<'a>(cs: &'a [Value], kind: &str) -> Vec<&'a Value> {
    cs.iter().filter(|c| c["kind"] == kind).collect()
}

/// The code string the runner emits for each error the fixture names.
fn emitted_codes() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = [
        PauseAbort::Input,
        PauseAbort::Viewer,
        PauseAbort::Cpu,
        PauseAbort::Foreground,
        PauseAbort::Composer,
        PauseAbort::Busy,
    ]
    .iter()
    .map(|a| RunnerError::PauseAborted(*a, String::new()).code())
    .collect();
    v.push(RunnerError::NotFound(String::new()).code());
    v.push(RunnerError::Pausing(String::new()).code());
    v.push(RunnerError::Busy(String::new()).code());
    v.push(RunnerError::BadRequest(String::new()).code());
    v.push(RunnerError::InvalidId.code());
    v
}

#[test]
fn every_request_case_round_trips_through_request() {
    let cs = cases();
    let reqs = of_kind(&cs, "request");
    assert!(reqs.len() >= 8, "fixture lost its request cases");
    for c in reqs {
        let req: Request = serde_json::from_value(c["json"].clone())
            .unwrap_or_else(|e| panic!("{}: does not parse: {e}", name(c)));
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            c["json"],
            "{}: serialises differently",
            name(c)
        );
    }
}

#[test]
fn a_misspelled_pause_key_is_rejected() {
    let mut j = fixture()["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "pause_request_policy")
        .unwrap()["json"]
        .clone();
    j["viewer_quiet_secs"] = Value::from(5);
    assert!(serde_json::from_value::<Request>(j).is_err());
}

#[test]
fn ping_capabilities_come_from_the_constant() {
    let cs = cases();
    let new = cs
        .iter()
        .find(|c| name(c) == "ping_reply_new_runner")
        .unwrap();
    let caps: Vec<&str> = new["json"]["data"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(caps, RUNNER_CAPABILITIES);
    let old = cs
        .iter()
        .find(|c| name(c) == "ping_reply_old_runner")
        .unwrap();
    assert!(old["json"]["data"].get("capabilities").is_none());
}

#[test]
fn memory_replies_parse_and_round_trip() {
    for c in cases() {
        if c["op"] != "memory" || c["kind"] != "reply" {
            continue;
        }
        let resp: Response = serde_json::from_value(c["json"].clone()).unwrap();
        let Response::Ok { data } = resp else {
            panic!("{}: not ok", name(&c));
        };
        let rep: MemoryReport =
            serde_json::from_value(data.clone()).unwrap_or_else(|e| panic!("{}: {e}", name(&c)));
        assert_eq!(serde_json::to_value(&rep).unwrap(), data, "{}", name(&c));
        let expect = &c["expect"];
        let psi = rep.host.user_slice.map(|p| p.full_avg10);
        assert_eq!(
            psi.map(Value::from).unwrap_or(Value::Null),
            expect["psi_full_avg10"],
            "{}",
            name(&c)
        );
        for t in &rep.terms {
            let key = format!("term_{}_anon_bytes", t.id);
            if let Some(want) = expect.get(&key) {
                let got = t
                    .facts
                    .as_ref()
                    .and_then(|f| f.memory.anon_bytes)
                    .map(Value::from)
                    .unwrap_or(Value::Null);
                assert_eq!(&got, want, "{key}");
            }
        }
    }
}

#[test]
fn pause_and_launch_ok_replies_carry_their_keys() {
    for c in cases() {
        if c["kind"] != "reply" || c["json"]["status"] != "ok" {
            continue;
        }
        let want: &[&str] = match (c["op"].as_str().unwrap(), name(&c)) {
            ("pause", _) => &[
                "state",
                "exit_status",
                "forced",
                "freed_bytes_est",
                "dirty_cwd",
            ],
            ("launch", _) => &["id", "pane_pid", "cols", "rows"],
            _ => continue,
        };
        let data = c["json"]["data"].as_object().unwrap();
        let mut keys: Vec<&str> = data.keys().map(String::as_str).collect();
        let mut want = want.to_vec();
        keys.sort_unstable();
        want.sort_unstable();
        assert_eq!(keys, want, "{}", name(&c));
    }
}

/// One test per error code the fixture names: the string is the one the
/// runner really emits, verbatim (colon in `aborted:*`).
#[test]
fn every_error_code_in_the_fixture_is_one_the_runner_emits() {
    let emitted = emitted_codes();
    let mut seen = 0;
    for c in cases() {
        if c["json"]["status"] != "err" {
            continue;
        }
        let code = c["json"]["code"].as_str().unwrap();
        if name(&c) == "pause_err_old_runner" {
            // What an OLD runner says; this build never emits it for `pause`.
            assert_eq!(code, "bad-request");
            continue;
        }
        assert!(
            emitted.contains(&code),
            "{}: {code} is not emitted",
            name(&c)
        );
        seen += 1;
    }
    // Seven err cases in the fixture; pause_err_old_runner is checked above and not counted.
    assert!(seen >= 6, "fixture lost error cases");
    assert_eq!(PauseAbort::Input.code(), "aborted:input");
    assert_eq!(PauseAbort::Viewer.code(), "aborted:viewer");
    assert_eq!(PauseAbort::Busy.code(), "aborted:busy");
    assert_eq!(RunnerError::Pausing(String::new()).code(), "pausing");
    assert_eq!(RunnerError::NotFound(String::new()).code(), "not-found");
}

#[test]
fn list_rows_match_session_entry_serialisation() {
    let mut n = 0;
    for c in cases() {
        if c["kind"] != "row" {
            continue;
        }
        n += 1;
        let j = &c["json"];
        let info: SessionInfo =
            serde_json::from_value(j.clone()).unwrap_or_else(|e| panic!("{}: {e}", name(&c)));
        assert_eq!(
            &serde_json::to_value(&info).unwrap(),
            j,
            "{} (SessionInfo)",
            name(&c)
        );
        // The runner's own serialiser produces the same row.
        let entry = SessionEntry {
            id: info.id.clone(),
            harness: info.harness.map(|h| h.as_str().to_string()),
            cwd: info.cwd.clone(),
            started_unix: info.started_unix,
            resume_sid: info.resume_sid.clone(),
            pane_pid: info.pane_pid,
            pane_dead: info.pane_dead,
            exit_code: info.exit_code,
            cols: info.cols,
            rows: info.rows,
            bracket_paste_flag: info.bracket_paste_flag,
            grid_owner: info.grid_owner.clone(),
            conf_version: info.conf_version,
            anchor_pid: info.anchor_pid,
            stale: info.stale,
            renderer: info.renderer,
            look: info.look,
            look_follows: info.look_follows,
            unresponsive: info.unresponsive,
            ended: info.ended.clone(),
            memory: info.memory.clone(),
            meta: info.meta.clone(),
        };
        assert_eq!(
            &serde_json::to_value(&entry).unwrap(),
            j,
            "{} (SessionEntry)",
            name(&c)
        );
        if let Some(sid) = c["expect"].get("resume_sid") {
            let got = info
                .ended
                .as_ref()
                .and_then(|e| e.resume_sid.clone())
                .or(info.resume_sid.clone());
            assert_eq!(
                got.map(Value::from).unwrap_or(Value::Null),
                *sid,
                "{}",
                name(&c)
            );
        }
        if c["expect"].get("offer_resume") == Some(&Value::Bool(false)) {
            assert!(info.unresponsive && info.ended.is_none(), "{}", name(&c));
        }
    }
    assert!(n >= 5, "fixture lost its row cases");
}

#[test]
fn ended_reply_rows_parse_and_round_trip() {
    let cs = cases();
    let c = cs.iter().find(|c| name(c) == "ended_reply").unwrap();
    let data = c["json"]["data"].clone();
    let rows: Vec<EndedRow> = serde_json::from_value(data.clone()).unwrap();
    assert_eq!(serde_json::to_value(&rows).unwrap(), data);
    let by_id = |id: &str| rows.iter().find(|r| r.id == id).unwrap();
    let paused = by_id("c0ffee01");
    assert_eq!(
        paused.ended.resume_sid.as_deref(),
        c["expect"]["c0ffee01"]["resume_sid"].as_str()
    );
    assert_eq!(
        by_id("deadbeef").resume_sid.as_deref(),
        c["expect"]["deadbeef"]["resume_sid"].as_str()
    );
    assert_eq!(
        by_id("70707070").ended.state,
        kb_term::wire::ExitState::Pausing
    );
}
