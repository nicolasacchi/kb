//! The shared browser (BROWSER): the hidden browser of one terminal that its
//! agent uses and the person can watch, take over and give back.
//!
//! The contract in words, with the states and who moves between them, is
//! `docs/kb-term.md` "The shared browser". This module is only its shapes: the
//! data of the `browser_*` ops of [`Request`](super::Request), the frames on the
//! connection of `browser_view`, the refusals and the limits. kb-server passes
//! the JSON on as it is, so the page reads the same shapes.
//!
//! What was typed, the address of the page and the words of the page are
//! [`Hidden`]: no formatted value shows them. An error of serde quotes its
//! input, so nobody logs or forwards one for `browser_input`.

use serde::{Deserialize, Serialize};

use super::WireError;

/// The capability a runner lists on `ping` when it has the ops of the shared
/// browser, switched on or not.
pub const BROWSER_CAPABILITY: &str = "browser";

/// Pictures a second at most, for all views of a terminal together.
pub const BROWSER_FPS_MAX: u32 = 6;
/// Pictures sent to one view and not yet confirmed by its `got`.
pub const BROWSER_FRAMES_IN_FLIGHT: u32 = 1;
/// Quality of the JPEG pictures.
pub const BROWSER_JPEG_QUALITY: u8 = 70;
/// The largest picture, header not counted: one envelope holds it.
pub const BROWSER_FRAME_MAX_BYTES: usize = 1_000_000;
/// The size a view may ask for, each side, in device pixels. The runner never
/// sends a picture larger than the page itself.
pub const BROWSER_VIEW_PX: std::ops::RangeInclusive<u16> = 160..=2560;
/// Views of one terminal at the same time.
pub const BROWSER_VIEWS_MAX: usize = 3;
/// Events in one `browser_input`.
pub const BROWSER_EVENTS_MAX: usize = 32;
/// Bytes of text in one `browser_input`, all its `text` events together.
pub const BROWSER_TEXT_MAX_BYTES: usize = 16 * 1024;
/// CSS pixels of one `wheel` event, each way.
pub const BROWSER_WHEEL_MAX: i32 = 4000;
/// Characters of the address that is shown.
pub const BROWSER_ADDRESS_MAX_CHARS: usize = 512;
/// Entries of a list the person can choose from, and characters of one.
pub const BROWSER_CHOICES_MAX: usize = 200;
/// Characters of one such entry.
pub const BROWSER_CHOICE_MAX_CHARS: usize = 100;
/// The agent counts as driving for so long after its last call.
pub const BROWSER_AGENT_QUIET_SECS: u64 = 10;
/// A browser nobody used, watched or holds for so long is closed. Never one the
/// person drove once: his login would go with it.
pub const BROWSER_UNUSED_CLOSE_SECS: u64 = 3600;
/// Browsers at the same time on one runner, when it is not told another number.
pub const BROWSERS_MAX_DEFAULT: usize = 4;

/// What the door tells an agent that calls while the person drives.
pub const BROWSER_HELD_WORDS: &str = "The person is using this browser now (for example to log \
in). Do not retry in a loop: wait until they say they are done, then continue on the same page.";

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

/// Who has the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BrowserState {
    /// No browser runs. The next call of the agent starts one.
    None,
    /// It is open and the agent made no call for [`BROWSER_AGENT_QUIET_SECS`].
    Idle,
    /// The agent drives.
    Agent,
    /// The person drives. The agent is cut off.
    Person,
    /// It ended without being asked to (see [`BrowserGone`]). The next call of
    /// the agent starts a new one.
    Gone,
}

/// Why a browser is [`BrowserState::Gone`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserGone {
    /// It crashed.
    Crashed,
    /// It took more memory than it may.
    Memory,
    /// It did not start.
    NotStarted,
}

/// Whether this terminal can have a browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserSetup {
    /// It can.
    Ready,
    /// Switched off in the runner's own options.
    Off,
    /// No Chromium on this host.
    NoBrowser,
    /// Chromium cannot use its sandbox here. It is never started without.
    NoSandbox,
    /// The terminal was started before the browser was switched on, so its
    /// agent does not know the door.
    OldTerminal,
}

/// Where the logins of the browser are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BrowserLogins {
    /// They go when the browser closes.
    Temporary,
    /// They stay for this project.
    Kept,
    /// They go when the browser closes, because another terminal uses the kept
    /// ones of this project.
    Elsewhere,
}

/// What kind of field has the focus in the page: which keyboard the phone
/// shows. `password` and `code` are never shown or kept by the page of kb.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BrowserFieldKind {
    /// Nothing one can type into.
    None,
    /// Text of any kind.
    Text,
    /// An e-mail address.
    Email,
    /// A telephone number.
    Tel,
    /// A number.
    Number,
    /// An address on the web.
    Url,
    /// A password.
    Password,
    /// A one-time code.
    Code,
    /// A list to choose from. No picture ever shows it open.
    Choice,
}

/// The field with the focus. Told only while the person drives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserField {
    /// Its kind.
    pub kind: BrowserFieldKind,
    /// The entries of a `choice`, else empty.
    pub choices: Vec<Hidden>,
    /// Which of them is chosen.
    pub chosen: Option<u16>,
}

/// The page that is shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserPage {
    /// Counts up each time another tab or window is shown, from 1. A picture
    /// and an input name it, so a tap never lands on a page that was not seen.
    pub n: u32,
    /// Scheme, host and path. Never a name, a password, a query or a fragment;
    /// the host in its ASCII form.
    pub address: Hidden,
    /// A password field is on it.
    pub login: bool,
}

/// How the browser of a terminal is: the answer of `browser_status` and of
/// every op that changes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserStatus {
    /// Who has it.
    pub state: BrowserState,
    /// Why it is `gone`.
    pub gone: Option<BrowserGone>,
    /// Whether this terminal can have one.
    pub setup: BrowserSetup,
    /// Name and version of the browser that was found.
    pub program: Option<String>,
    /// The page, when one is open.
    pub page: Option<BrowserPage>,
    /// The field with the focus, while the person drives.
    pub field: Option<BrowserField>,
    /// Where its logins are.
    pub logins: BrowserLogins,
    /// Kept logins of this project are on the disk.
    pub kept: bool,
    /// Since when the person drives (unix seconds).
    pub person_since_unix: Option<i64>,
}

/// Success payload of `browser_take`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserTakeData {
    /// Who drives: every input and the give back name it. A later take makes a
    /// new one, and this one is over.
    pub hold: Hidden,
    /// The page was loaded anew, so what the agent left listening in it is
    /// gone. `false` when that could have lost something the page held.
    pub reloaded: bool,
    /// The browser now.
    pub status: BrowserStatus,
}

/// Success payload of `browser_give`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserGiveData {
    /// So many password and code fields were emptied.
    pub emptied: u32,
    /// The browser now.
    pub status: BrowserStatus,
}

/// Success payload of `browser_input`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserInputData {
    /// The number of the last batch that was taken.
    pub seq: u64,
    /// So many events of the batch were done. Fewer than were sent when
    /// another page came up in between: the rest is dropped, never moved to it.
    pub done: u16,
    /// The browser now, with the field that has the focus.
    pub status: BrowserStatus,
}

/// Success payload of `browser_view`; then the connection is the view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserViewData {
    /// The id of the view (`[a-z0-9]{8,16}`). A take names it.
    pub view: String,
}

/// A key of [`BrowserEvent::Key`] (closed set). Everything that prints is text.
/// `back` and `reload` are the two buttons of a browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserKey {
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

/// One thing the person does. `x` and `y` are parts of the picture: 0 is its
/// left or top edge, 65535 the other one, whatever its size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum BrowserEvent {
    /// A tap or a click of the main button.
    Tap {
        /// From the left.
        x: u16,
        /// From the top.
        y: u16,
    },
    /// The wheel, or a finger that scrolls, in CSS pixels of the page. Down
    /// and right are positive.
    Wheel {
        /// From the left.
        x: u16,
        /// From the top.
        y: u16,
        /// To the right.
        dx: i32,
        /// Down.
        dy: i32,
    },
    /// Text as it was typed or pasted, accents composed.
    Text {
        /// The text.
        text: Hidden,
    },
    /// A key that prints nothing.
    Key {
        /// Which one.
        key: BrowserKey,
    },
    /// An entry of the list that has the focus.
    Choose {
        /// Its place in `choices`.
        index: u16,
    },
}

/// Text frames of a view, runner to page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum BrowserServerFrame {
    /// How the browser is. The first frame of a view, and again at each
    /// change; before the first picture of a page with a new number.
    State {
        /// The id of this view: a take names it.
        view: String,
        /// This view is the one that drives.
        here: bool,
        /// The browser now.
        status: BrowserStatus,
    },
}

/// Text frames of a view, page to runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase", deny_unknown_fields)]
pub enum BrowserClientFrame {
    /// The room for the picture, in device pixels, the zoom counted in.
    Size {
        /// Width.
        w: u16,
        /// Height.
        h: u16,
    },
    /// The picture with this number is on the screen: the next may come.
    Got {
        /// Its number.
        frame: u32,
    },
}

/// Length of the header of a picture.
pub const BROWSER_FRAME_HEADER: usize = 16;
/// The one kind of picture so far. A page skips a kind it does not know.
pub const BROWSER_FRAME_JPEG: u8 = 1;

/// A picture: one binary frame, runner to page. Big-endian: version (1), kind,
/// two bytes 0, `frame` u32, `page` u32, `css_w` u16, `css_h` u16, then the
/// picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserFrameHead {
    /// What the bytes are ([`BROWSER_FRAME_JPEG`]).
    pub kind: u8,
    /// Number of the picture in this view, from 1.
    pub frame: u32,
    /// Number of the page it shows ([`BrowserPage::n`]).
    pub page: u32,
    /// Width of what it shows, in CSS pixels.
    pub css_w: u16,
    /// Height of it.
    pub css_h: u16,
}

/// Write one picture.
pub fn encode_browser_frame(head: &BrowserFrameHead, picture: &[u8]) -> Result<Vec<u8>, WireError> {
    if picture.is_empty() || picture.len() > BROWSER_FRAME_MAX_BYTES {
        return Err(WireError::BadEnvelope);
    }
    let mut out = Vec::with_capacity(BROWSER_FRAME_HEADER + picture.len());
    out.extend_from_slice(&[1, head.kind, 0, 0]);
    out.extend_from_slice(&head.frame.to_be_bytes());
    out.extend_from_slice(&head.page.to_be_bytes());
    out.extend_from_slice(&head.css_w.to_be_bytes());
    out.extend_from_slice(&head.css_h.to_be_bytes());
    out.extend_from_slice(picture);
    Ok(out)
}

/// Read one picture.
pub fn decode_browser_frame(bytes: &[u8]) -> Result<(BrowserFrameHead, &[u8]), WireError> {
    if bytes.len() <= BROWSER_FRAME_HEADER {
        return Err(WireError::ShortBinaryFrame);
    }
    if bytes[0] != 1 || bytes.len() - BROWSER_FRAME_HEADER > BROWSER_FRAME_MAX_BYTES {
        return Err(WireError::BadEnvelope);
    }
    let u32_at =
        |i: usize| u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let u16_at = |i: usize| u16::from_be_bytes([bytes[i], bytes[i + 1]]);
    let head = BrowserFrameHead {
        kind: bytes[1],
        frame: u32_at(4),
        page: u32_at(8),
        css_w: u16_at(12),
        css_h: u16_at(14),
    };
    Ok((head, &bytes[BROWSER_FRAME_HEADER..]))
}

/// Why a `browser_*` op was refused, beside `bad-request`, `invalid-id` and
/// `no-session`. The code is the `code` of the error, the sentence its
/// `message` and what the person reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserRefusal {
    /// [`BrowserSetup::Off`].
    Off,
    /// [`BrowserSetup::NoBrowser`].
    Missing,
    /// [`BrowserSetup::NoSandbox`].
    NoSandbox,
    /// [`BrowserSetup::OldTerminal`].
    OldTerminal,
    /// No page is open.
    NotOpen,
    /// The hold is not, or no longer, the one that drives.
    NotDriving,
    /// The input is for a page that is not shown any more.
    PageChanged,
    /// A batch is missing before this one.
    OutOfOrder,
    /// A password field could not be emptied: the agent stays cut off.
    NotEmptied,
    /// The kept logins are used by another terminal.
    InUse,
    /// [`BROWSER_VIEWS_MAX`] are open.
    TooManyViews,
    /// The browser did not answer.
    NoAnswer,
}

impl BrowserRefusal {
    /// Every refusal, in the order of `tests/golden/browser_refusals.json`.
    pub const ALL: [BrowserRefusal; 12] = [
        BrowserRefusal::Off,
        BrowserRefusal::Missing,
        BrowserRefusal::NoSandbox,
        BrowserRefusal::OldTerminal,
        BrowserRefusal::NotOpen,
        BrowserRefusal::NotDriving,
        BrowserRefusal::PageChanged,
        BrowserRefusal::OutOfOrder,
        BrowserRefusal::NotEmptied,
        BrowserRefusal::InUse,
        BrowserRefusal::TooManyViews,
        BrowserRefusal::NoAnswer,
    ];

    /// The `code` on the wire.
    pub fn code(self) -> &'static str {
        match self {
            BrowserRefusal::Off => "browser-off",
            BrowserRefusal::Missing => "browser-missing",
            BrowserRefusal::NoSandbox => "browser-no-sandbox",
            BrowserRefusal::OldTerminal => "browser-old-terminal",
            BrowserRefusal::NotOpen => "browser-not-open",
            BrowserRefusal::NotDriving => "browser-not-driving",
            BrowserRefusal::PageChanged => "browser-page-changed",
            BrowserRefusal::OutOfOrder => "browser-out-of-order",
            BrowserRefusal::NotEmptied => "browser-not-emptied",
            BrowserRefusal::InUse => "browser-in-use",
            BrowserRefusal::TooManyViews => "browser-too-many-views",
            BrowserRefusal::NoAnswer => "browser-no-answer",
        }
    }

    /// What the person reads.
    pub fn sentence(self) -> &'static str {
        match self {
            BrowserRefusal::Off => "The browser is switched off on this machine.",
            BrowserRefusal::Missing => "No Chromium was found on this machine.",
            BrowserRefusal::NoSandbox => {
                "Chromium cannot protect itself on this machine, so kb does not start it."
            }
            BrowserRefusal::OldTerminal => {
                "This terminal was started before the browser was switched on. Restart it."
            }
            BrowserRefusal::NotOpen => "The agent has no page open now.",
            BrowserRefusal::NotDriving => "You are not driving any more. Press Take over.",
            BrowserRefusal::PageChanged => "Another page came up. Look at it, then go on.",
            BrowserRefusal::OutOfOrder => "Something you typed got lost. Check the field.",
            BrowserRefusal::NotEmptied => {
                "A password is still in the page. Reload the page, then give back."
            }
            BrowserRefusal::InUse => "Another terminal is using these logins now.",
            BrowserRefusal::TooManyViews => "The browser is open in too many places. Close one.",
            BrowserRefusal::NoAnswer => "The browser does not answer.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Request, MAX_ENVELOPE_LEN};
    use super::*;

    #[test]
    fn what_was_typed_and_the_address_are_in_no_formatted_value() {
        let raw = r#"{"op":"browser_input","id":"abcd1234","hold":"hold-canary","seq":1,"page":1,"events":[{"kind":"text","text":"typed-canary"}]}"#;
        let req: Request = serde_json::from_str(raw).unwrap();
        let page = BrowserPage {
            n: 1,
            address: Hidden("https://address-canary.example/".to_string()),
            login: true,
        };
        let shown = format!("{req:?} {page:?} {page:#?}");
        assert!(!shown.contains("canary"), "{shown}");
        assert_eq!(serde_json::to_string(&req).unwrap(), raw);
    }

    #[test]
    fn the_largest_picture_fits_one_envelope() {
        let head = BrowserFrameHead {
            kind: BROWSER_FRAME_JPEG,
            frame: 1,
            page: 1,
            css_w: 1,
            css_h: 1,
        };
        let most = vec![7u8; BROWSER_FRAME_MAX_BYTES];
        let frame = encode_browser_frame(&head, &most).unwrap();
        assert!(frame.len() < MAX_ENVELOPE_LEN);
        assert_eq!(decode_browser_frame(&frame), Ok((head, &most[..])));
        let over = vec![7u8; BROWSER_FRAME_MAX_BYTES + 1];
        assert!(encode_browser_frame(&head, &over).is_err());
        assert!(encode_browser_frame(&head, &[]).is_err());
        assert!(decode_browser_frame(&frame[..BROWSER_FRAME_HEADER]).is_err());
        let mut newer = frame;
        newer[0] = 2;
        assert!(decode_browser_frame(&newer).is_err());
    }
}
