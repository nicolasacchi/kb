//! The wire of the shared browser (BROWSER) against `tests/golden-browser`:
//! every file is read and written again byte for byte. kb-server reads the same
//! files (`terminal/browser.rs`), so neither side can change a shape alone.
//! They have a folder of their own because the tap's twin lists `tests/golden`
//! in full and has nothing to do with a browser.

use std::path::Path;

use kb_term::wire::{
    decode_browser_frame, encode_browser_frame, BrowserClientFrame, BrowserFrameHead,
    BrowserGiveData, BrowserInputData, BrowserRefusal, BrowserServerFrame, BrowserStatus,
    BrowserTakeData, BrowserViewData, Request, SessionInfo, BROWSER_FRAME_JPEG,
};
use serde::de::DeserializeOwned;
use serde::Serialize;

fn golden(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden-browser")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn round_trip<T: DeserializeOwned + Serialize>(name: &str) -> T {
    let raw = golden(name);
    let value: T = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(serde_json::to_string(&value).unwrap(), raw, "{name}");
    value
}

#[test]
fn every_golden_is_read_and_written_byte_for_byte() {
    let requests = [
        "req_status.json",
        "req_take.json",
        "req_give.json",
        "req_input.json",
        "req_keep.json",
        "req_forget.json",
        "req_view.json",
    ];
    let states = [
        "status_none.json",
        "status_agent.json",
        "status_person.json",
        "status_choice.json",
        "status_gone.json",
        "status_off.json",
    ];
    for name in requests {
        round_trip::<Request>(name);
    }
    for name in states {
        round_trip::<BrowserStatus>(name);
    }
    round_trip::<BrowserTakeData>("take_data.json");
    round_trip::<BrowserGiveData>("give_data.json");
    round_trip::<BrowserInputData>("input_data.json");
    round_trip::<BrowserViewData>("view_data.json");
    round_trip::<BrowserServerFrame>("sframe_state.json");
    round_trip::<BrowserClientFrame>("cframe_size.json");
    round_trip::<BrowserClientFrame>("cframe_got.json");

    // A file nobody reads would be a shape nobody keeps.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden-browser");
    let files = std::fs::read_dir(dir).unwrap().count();
    assert_eq!(files, requests.len() + states.len() + 7 + 2);
}

#[test]
fn a_picture_matches_its_golden() {
    let head = BrowserFrameHead {
        kind: BROWSER_FRAME_JPEG,
        frame: 41,
        page: 2,
        css_w: 1280,
        css_h: 720,
    };
    let picture = [0xff, 0xd8, 0xff, 0xe0];
    let bytes = encode_browser_frame(&head, &picture).unwrap();
    assert_eq!(hex::encode(&bytes), golden("frame.hex"));
    assert_eq!(decode_browser_frame(&bytes), Ok((head, &picture[..])));
}

#[test]
fn every_refusal_has_its_own_code_and_one_plain_sentence() {
    let listed: Vec<_> = BrowserRefusal::ALL
        .iter()
        .map(|r| (r.code().to_string(), r.sentence().to_string()))
        .collect();
    let golden: Vec<serde_json::Value> = serde_json::from_str(&golden("refusals.json")).unwrap();
    let golden: Vec<_> = golden
        .iter()
        .map(|r| {
            let word = |key: &str| r[key].as_str().unwrap().to_string();
            (word("code"), word("sentence"))
        })
        .collect();
    assert_eq!(listed, golden);
    let codes: std::collections::BTreeSet<_> = listed.iter().map(|(code, _)| code).collect();
    assert_eq!(codes.len(), listed.len());
}

#[test]
fn what_the_page_sends_is_a_closed_set() {
    for bad in [
        r#"{"op":"browser_take","id":"abcd1234"}"#,
        r#"{"op":"browser_keep","id":"abcd1234","keep":true,"for":"ever"}"#,
        r#"{"op":"browser_input","id":"abcd1234","hold":"h","seq":1,"page":1,"events":[{"kind":"script","text":"x"}]}"#,
        r#"{"op":"browser_input","id":"abcd1234","hold":"h","seq":1,"page":1,"events":[{"kind":"key","key":"f12"}]}"#,
        r#"{"op":"browser_input","id":"abcd1234","hold":"h","seq":1,"page":1,"events":[{"kind":"tap","x":70000,"y":1}]}"#,
    ] {
        assert!(serde_json::from_str::<Request>(bad).is_err(), "{bad}");
    }
    assert!(serde_json::from_str::<BrowserClientFrame>(r#"{"t":"text","text":"x"}"#).is_err());
}

#[test]
fn a_row_says_who_has_the_browser_only_when_there_is_one() {
    let old = include_str!("golden/session_info.json");
    let mut row: SessionInfo = serde_json::from_str(old).unwrap();
    assert_eq!(row.browser, None);
    assert_eq!(serde_json::to_string(&row).unwrap(), old);
    row.browser = Some(kb_term::wire::BrowserState::Person);
    let raw = serde_json::to_string(&row).unwrap();
    assert!(raw.contains(r#""browser":"person""#), "{raw}");
    assert_eq!(serde_json::from_str::<SessionInfo>(&raw).unwrap(), row);
}
