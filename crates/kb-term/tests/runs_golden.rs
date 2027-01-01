//! The wire of the runs (RUNS) against `tests/golden-runs`: every file is read
//! and written again byte for byte. kb-server reads the same files
//! (`terminal/runs.rs`), so neither side can change a shape alone.

use std::path::{Path, PathBuf};

use kb_term::wire::{
    Request, RunCloseData, RunData, RunProgramsData, RunRefusal, RunTextData, RunsData,
    RUN_RESULT_MAX_BYTES,
};
use serde::de::DeserializeOwned;
use serde::Serialize;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden-runs")
}

fn round_trip<T: DeserializeOwned + Serialize>(name: &str) -> T {
    let raw = std::fs::read_to_string(dir().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let value: T = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(serde_json::to_string(&value).unwrap(), raw, "{name}");
    value
}

#[test]
fn every_golden_is_read_and_written_byte_for_byte() {
    let mut seen = 0;
    for file in std::fs::read_dir(dir()).unwrap() {
        let name = file.unwrap().file_name().into_string().unwrap();
        match name.as_str() {
            "refusals.json" => {}
            "runs.json" => drop(round_trip::<RunsData>(&name)),
            "programs_data.json" => drop(round_trip::<RunProgramsData>(&name)),
            "text_data.json" => drop(round_trip::<RunTextData>(&name)),
            "close_data.json" => drop(round_trip::<RunCloseData>(&name)),
            req if req.starts_with("req_") => drop(round_trip::<Request>(req)),
            run if run.starts_with("run_") => drop(round_trip::<RunData>(run)),
            other => panic!("{other} is a shape nobody keeps"),
        }
        seen += 1;
    }
    assert_eq!(seen, 22);
}

#[test]
fn every_refusal_has_its_own_code_and_one_plain_sentence() {
    let listed: Vec<serde_json::Value> = RunRefusal::ALL
        .iter()
        .map(|r| serde_json::json!({"code": r.code(), "sentence": r.sentence()}))
        .collect();
    let raw = std::fs::read_to_string(dir().join("refusals.json")).unwrap();
    let golden: Vec<serde_json::Value> = serde_json::from_str(&raw).unwrap();
    assert_eq!(listed, golden);
    let codes: std::collections::BTreeSet<_> = RunRefusal::ALL.iter().map(|r| r.code()).collect();
    assert_eq!(codes.len(), RunRefusal::ALL.len());
}

#[test]
fn what_the_page_sends_is_a_closed_set() {
    for bad in [
        r#"{"op":"run_start","id":"abcd1234","block":"b","shell":"fish","script":false,"steps":["ls"],"cols":80,"rows":20}"#,
        r#"{"op":"run_start","id":"abcd1234","block":"b","shell":"bash","script":false,"steps":["ls"],"cols":80,"rows":20,"env":{"A":"1"}}"#,
        r#"{"op":"run_start","id":"abcd1234","block":"b","shell":"bash","script":false,"steps":["ls"],"cols":80,"rows":20,"cwd":"/"}"#,
        r#"{"op":"run_go","id":"abcd1234","run":"r7k2m9qa4b","from":2}"#,
        r#"{"op":"run_stop","id":"abcd1234"}"#,
    ] {
        assert!(serde_json::from_str::<Request>(bad).is_err(), "{bad}");
    }
}

/// A line around the result still fits a message of 8 KB.
const _: () = assert!(RUN_RESULT_MAX_BYTES + 1024 <= 8192);
