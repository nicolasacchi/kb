//! The shared browser of a terminal (BROWSER): what passes between the page and
//! the daemon. The contract in words is `docs/kb-term.md` "The shared browser".
//!
//! Only the shapes are here; the routes are `browser_routes` and the pictures
//! `browser_ws`. The shapes are `kb-term`'s (`wire/browser.rs`), kept in step by
//! the files in `crates/kb-term/tests/golden-browser`. The words a newer runner may
//! add (a state, a kind of field) are kept as they are, so they reach the page
//! instead of failing here.
//!
//! What was typed, the address of the page and its words are [`Hidden`]. An
//! error of serde quotes its input: the routes answer their own sentence and
//! never log or forward one.

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

/// Browser sockets of the whole daemon at the same time, beside those of the
/// terminals.
pub const MAX_BROWSER_SOCKETS: usize = 12;
/// The largest body of `POST .../browser/input`: 16 KiB of text, each byte
/// escaped, and its envelope.
pub const MAX_INPUT_BODY_BYTES: usize = 112 * 1024;
/// The largest body of the other `POST`s.
pub const MAX_BODY_BYTES: usize = 1024;
/// The largest text frame a page may send on the socket.
pub const MAX_CLIENT_FRAME_BYTES: usize = 256;

/// The size a view may ask for, each side, in device pixels.
pub const VIEW_PX: std::ops::RangeInclusive<u16> = 160..=2560;
/// Events in one input.
pub const MAX_EVENTS: usize = 32;
/// Bytes of text in one input, all its `text` events together.
pub const MAX_TEXT_BYTES: usize = 16 * 1024;
/// CSS pixels of one `wheel` event, each way.
pub const MAX_WHEEL: i32 = 4000;

/// Text that no log line, panic message or formatted value may show. On the
/// wire it is a plain string.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Hidden(pub String);

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hidden")
    }
}

// How the browser of a terminal is: the answer of `GET /api/terms/{id}/browser`,
// of keep and of forget, and the news on the socket. `state` is who has it.
// `gone` is why it ended, only in the state of that name. `setup` other than
// "ready": this terminal can have none. `kept`: logins of this project are on
// the disk. `field` is told only while the person drives. (Plain comments: ts-rs
// would copy doc comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermBrowserStatus {
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"none\" | \"idle\" | \"agent\" | \"person\" | \"gone\"")
    )]
    pub state: String,
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"crashed\" | \"memory\" | \"not-started\" | null")
    )]
    pub gone: Option<String>,
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"ready\" | \"off\" | \"no-browser\" | \"no-sandbox\" | \"old-terminal\"")
    )]
    pub setup: String,
    pub program: Option<String>,
    pub page: Option<TermBrowserPage>,
    pub field: Option<TermBrowserField>,
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"temporary\" | \"kept\" | \"elsewhere\"")
    )]
    pub logins: String,
    pub kept: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub person_since_unix: Option<i64>,
}

// The page that is shown. `n` counts up when another tab or window is shown.
// `address` is scheme, host and path, nothing more. `login`: a password field
// is on it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermBrowserPage {
    pub n: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "string"))]
    pub address: Hidden,
    pub login: bool,
}

// The field with the focus. `choices` are the entries of a "choice".
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermBrowserField {
    #[cfg_attr(
        feature = "ts-export",
        ts(
            type = "\"none\" | \"text\" | \"email\" | \"tel\" | \"number\" | \"url\" | \"password\" | \"code\" | \"choice\""
        )
    )]
    pub kind: String,
    #[cfg_attr(feature = "ts-export", ts(type = "Array<string>"))]
    pub choices: Vec<Hidden>,
    pub chosen: Option<u16>,
}

// The body of `POST .../browser/take`. `view` is the id the first
// frame of the socket named.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermBrowserTake {
    pub view: String,
}

// Its answer. `hold` goes with every input and with the give back; it is kept in
// memory only. `reloaded` false: the page could not be loaded anew by itself.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermBrowserTaken {
    #[cfg_attr(feature = "ts-export", ts(type = "string"))]
    pub hold: Hidden,
    pub reloaded: bool,
    pub status: TermBrowserStatus,
}

// The body of `POST .../browser/give`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermBrowserGive {
    #[cfg_attr(feature = "ts-export", ts(type = "string"))]
    pub hold: Hidden,
}

// Its answer: so many password and code fields were emptied.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermBrowserGiven {
    pub emptied: u32,
    pub status: TermBrowserStatus,
}

// The body of `POST .../browser/input`. `seq` counts from 1 at each take; one
// batch is under way at a time. `page` is the `n` of the page the person saw.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermBrowserInput {
    #[cfg_attr(feature = "ts-export", ts(type = "string"))]
    pub hold: Hidden,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub seq: u64,
    pub page: u32,
    pub events: Vec<TermBrowserEvent>,
}

// Its answer. `done` below the number of events: another page came up, and the
// rest was dropped.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermBrowserDone {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub seq: u64,
    pub done: u16,
    pub status: TermBrowserStatus,
}

// The body of `POST .../browser/keep`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermBrowserKeep {
    pub keep: bool,
}

// A key that prints nothing; the last two are the buttons of a browser.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermBrowserKey {
    Enter,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Escape,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    SelectAll,
    Back,
    Reload,
}

// One thing the person does. `x` and `y` are parts of the picture, 0 to 65535.
// `dx` and `dy` are CSS pixels of the page.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum TermBrowserEvent {
    Tap {
        x: u16,
        y: u16,
    },
    Wheel {
        x: u16,
        y: u16,
        dx: i32,
        dy: i32,
    },
    Text {
        #[cfg_attr(feature = "ts-export", ts(type = "string"))]
        text: Hidden,
    },
    Key {
        key: TermBrowserKey,
    },
    Choose {
        index: u16,
    },
}

// The text frames of the socket, daemon to page. The daemon passes them on as
// they came. `here`: this view is the one that drives.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum TermBrowserNews {
    State {
        view: String,
        here: bool,
        status: TermBrowserStatus,
    },
}

// The text frames of the socket, page to daemon. The daemon reads them and
// sends them on only when they are one of these.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase", deny_unknown_fields)]
pub enum TermBrowserSay {
    Size { w: u16, h: u16 },
    Got { frame: u32 },
}

/// `urn:kb:errors:terminal-browser-disabled`: `[terminal] browser` is off (404).
pub const ERR_BROWSER_DISABLED: (&str, &str) = (
    "urn:kb:errors:terminal-browser-disabled",
    "The browser is switched off in kb.",
);
/// `urn:kb:errors:terminal-runner-too-old`: the runner has no shared browser (409).
pub const ERR_BROWSER_TOO_OLD: (&str, &str) = (
    "urn:kb:errors:terminal-runner-too-old",
    "kb-term on this machine is too old for the browser. Update it.",
);

/// The refusals of the runner: its code, the problem type and the status. The
/// sentence is the runner's own, one of a fixed list, and is passed on.
pub const REFUSALS: [(&str, &str, StatusCode); 12] = [
    (
        "browser-off",
        "urn:kb:errors:terminal-browser-off",
        StatusCode::CONFLICT,
    ),
    (
        "browser-missing",
        "urn:kb:errors:terminal-browser-missing",
        StatusCode::CONFLICT,
    ),
    (
        "browser-no-sandbox",
        "urn:kb:errors:terminal-browser-no-sandbox",
        StatusCode::CONFLICT,
    ),
    (
        "browser-old-terminal",
        "urn:kb:errors:terminal-browser-old-terminal",
        StatusCode::CONFLICT,
    ),
    (
        "browser-not-open",
        "urn:kb:errors:terminal-browser-not-open",
        StatusCode::CONFLICT,
    ),
    (
        "browser-not-driving",
        "urn:kb:errors:terminal-browser-not-driving",
        StatusCode::CONFLICT,
    ),
    (
        "browser-page-changed",
        "urn:kb:errors:terminal-browser-page-changed",
        StatusCode::CONFLICT,
    ),
    (
        "browser-out-of-order",
        "urn:kb:errors:terminal-browser-out-of-order",
        StatusCode::CONFLICT,
    ),
    (
        "browser-not-emptied",
        "urn:kb:errors:terminal-browser-not-emptied",
        StatusCode::CONFLICT,
    ),
    (
        "browser-in-use",
        "urn:kb:errors:terminal-browser-in-use",
        StatusCode::CONFLICT,
    ),
    (
        "browser-too-many-views",
        "urn:kb:errors:terminal-browser-too-many-views",
        StatusCode::CONFLICT,
    ),
    (
        "browser-no-answer",
        "urn:kb:errors:terminal-browser-no-answer",
        StatusCode::SERVICE_UNAVAILABLE,
    ),
];

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;

    use super::*;
    use crate::terminal::wire::RunnerRequest;

    macro_rules! golden {
        ($name:literal) => {
            include_str!(concat!("../../../kb-term/tests/golden-browser/", $name))
        };
    }

    fn round_trip<T: DeserializeOwned + Serialize>(raw: &str) -> T {
        let value: T = serde_json::from_str(raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(serde_json::to_string(&value).unwrap(), raw);
        value
    }

    #[test]
    fn the_shapes_are_the_runners() {
        for raw in [
            golden!("req_status.json"),
            golden!("req_take.json"),
            golden!("req_give.json"),
            golden!("req_input.json"),
            golden!("req_keep.json"),
            golden!("req_forget.json"),
            golden!("req_view.json"),
        ] {
            round_trip::<RunnerRequest>(raw);
        }
        for raw in [
            golden!("status_none.json"),
            golden!("status_agent.json"),
            golden!("status_person.json"),
            golden!("status_choice.json"),
            golden!("status_gone.json"),
            golden!("status_off.json"),
        ] {
            round_trip::<TermBrowserStatus>(raw);
        }
        round_trip::<TermBrowserTaken>(golden!("take_data.json"));
        round_trip::<TermBrowserGiven>(golden!("give_data.json"));
        round_trip::<TermBrowserDone>(golden!("input_data.json"));
        round_trip::<TermBrowserNews>(golden!("sframe_state.json"));
        round_trip::<TermBrowserSay>(golden!("cframe_size.json"));
        round_trip::<TermBrowserSay>(golden!("cframe_got.json"));
    }

    #[test]
    fn every_refusal_of_the_runner_has_a_problem_type() {
        let runner: Vec<serde_json::Value> =
            serde_json::from_str(golden!("refusals.json")).unwrap();
        let codes: Vec<_> = runner.iter().map(|r| r["code"].as_str().unwrap()).collect();
        let known: Vec<_> = REFUSALS.iter().map(|(code, _, _)| *code).collect();
        assert_eq!(known, codes);
        for (code, urn, _) in REFUSALS {
            assert_eq!(urn, format!("urn:kb:errors:terminal-{code}"));
        }
    }

    #[test]
    fn a_word_of_a_newer_runner_reaches_the_page() {
        let raw = golden!("status_none.json").replace("\"none\"", "\"asleep\"");
        assert_eq!(round_trip::<TermBrowserStatus>(&raw).state, "asleep");
    }

    #[test]
    fn nothing_typed_and_no_address_is_in_a_formatted_value() {
        let body =
            r#"{"hold":"canary","seq":1,"page":1,"events":[{"kind":"text","text":"canary"}]}"#;
        let body: TermBrowserInput = serde_json::from_str(body).unwrap();
        let taken: TermBrowserTaken = serde_json::from_str(golden!("take_data.json")).unwrap();
        let shown = format!("{body:?} {taken:?}");
        assert!(!shown.contains("canary"), "{shown}");
        assert!(!shown.contains("example.com"), "{shown}");
    }
}
