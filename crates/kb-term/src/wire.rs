//! The kb-term/1 wire contract: text frames, binary frames, and the runner RPC.
//!
//! The TypeScript twin (tap) and kb-server mirror this module; it is pinned by
//! the golden JSON files under `tests/golden`. Later changes are additive
//! only, with the goldens updated in the same change. Server-side types
//! tolerate additive fields on read (no `deny_unknown_fields`) so the twin can
//! ignore unknown keys; client and request types use `deny_unknown_fields` so
//! malformed input fails loudly. All types serialize `None` as an explicit
//! `null` (no `skip_serializing_if`) and the goldens record those nulls.
//!
//! The runner talks JSON over runner.sock; kb-termd (runner), the kb-server
//! relay, the local terminal client, the tap, and the SPA all consume these
//! shapes. Binary frames carry an 8-byte big-endian u64 absolute offset of
//! payload byte 0 followed by the payload.
//!
//! Envelope id vs session id: on runner.sock each request line is
//! `{"v":1,"id":<n>,"op":...}` with a numeric request id, but most ops carry
//! their own string session id in a field also named `id`. The two never
//! coexist on one line: a client writes the numeric envelope id only for ops
//! with no `id` (ping, list, launch); an id-carrying op keeps its session id
//! there, the runner treats a string `id` as the session id, and the reply
//! echoes whatever `id` the line carried, so the client correlates on it.
//!
//! [`Harness`] mirrors `kb_core::sessions::HARNESSES` in kb-core without a
//! dependency edge; a drift test pinning [`Harness::ALL`] to that constant
//! lands in a later unit (this crate stays kb-core-free on purpose).

use serde::{Deserialize, Serialize};

mod browser;
pub use browser::*;
mod runs;
pub use runs::*;

/// The wire protocol name for this contract.
pub const PROTO: &str = "kb-term/1";

/// A harness known to the terminal substrate (closed set).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Harness {
    /// Claude Code.
    Claude,
    /// Codex.
    Codex,
    /// OpenCode.
    Opencode,
    /// Grok.
    Grok,
    /// Omp.
    Omp,
}

impl Harness {
    /// Every harness in wire order; the order is significant and pinned.
    pub const ALL: [Harness; 5] = [
        Harness::Claude,
        Harness::Codex,
        Harness::Opencode,
        Harness::Grok,
        Harness::Omp,
    ];

    /// The lowercase wire name of this harness.
    pub fn as_str(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Opencode => "opencode",
            Harness::Grok => "grok",
            Harness::Omp => "omp",
        }
    }

    /// The harness named by `s` (its lowercase wire name), or `None`.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|h| h.as_str() == s)
    }
}

/// How the harness renders (closed set; `classic` is the default and is
/// never put on the wire). Anything else is rejected at parse time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Renderer {
    /// The main-screen renderer (native scroll-back; the default).
    Classic,
    /// The harness's own full-screen renderer on the alternate screen
    /// (Claude and omp have one, see [`Renderer::fullscreen_fits`]).
    Fullscreen,
}

impl Renderer {
    /// Every renderer in wire order (also the capability list the runner
    /// reports on `ping`).
    pub const ALL: [Renderer; 2] = [Renderer::Classic, Renderer::Fullscreen];

    /// The harnesses this runner can launch full screen (reported on `ping`
    /// beside [`Renderer::ALL`], which an older runner reported for Claude
    /// alone).
    pub const FULLSCREEN_HARNESSES: [Harness; 2] = [Harness::Claude, Harness::Omp];

    /// Whether `harness` can be launched full screen. A handoff into Claude
    /// stays classic; one into omp may be full screen, because the omp that
    /// `kb` starts reads the same overlay.
    pub fn fullscreen_fits(harness: Harness, handoff: bool) -> bool {
        Self::FULLSCREEN_HARNESSES.contains(&harness) && !(handoff && harness == Harness::Claude)
    }

    /// The lowercase wire name of this renderer.
    pub fn as_str(self) -> &'static str {
        match self {
            Renderer::Classic => "classic",
            Renderer::Fullscreen => "fullscreen",
        }
    }

    /// The renderer named by `s` (its lowercase wire name), or `None`.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|r| r.as_str() == s)
    }
}

/// Whether the terminal is shown on a light or a dark background (closed
/// set). Only the word travels: the two colours each stands for are the
/// runner's (`responder::ResponderCfg`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// Dark text on a light background.
    Light,
    /// Light text on a dark background.
    Dark,
}

impl Look {
    /// Every look in wire order.
    pub const ALL: [Look; 2] = [Look::Light, Look::Dark];

    /// The lowercase wire name of this look.
    pub fn as_str(self) -> &'static str {
        match self {
            Look::Light => "light",
            Look::Dark => "dark",
        }
    }

    /// The look named by `s` (its lowercase wire name), or `None`.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|l| l.as_str() == s)
    }
}

/// Whether `s` is a valid terminal session id.
///
/// Ids are 8..=12 characters drawn from `[a-z0-9]` only.
pub fn is_valid_term_id(s: &str) -> bool {
    (8..=12).contains(&s.len())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Longest accepted tap stream epoch (the tap mints 32 hex characters).
pub const MAX_EPOCH_LEN: usize = 64;

/// True for a well-formed tap stream epoch as a client may echo it: 1..=64
/// ASCII alphanumerics, `-` or `_`. The tap compares epochs by equality
/// only, so this bound exists to keep an arbitrary client string out of
/// the tap control path, never to interpret an epoch.
pub fn is_valid_epoch(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_EPOCH_LEN
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Whether `s` is a valid sha256 hex digest (a media key).
///
/// Media keys ([`ServerFrame::Imagedef`] and [`Request::Media`]) are 64
/// lowercase hex characters. Callers validate client-supplied keys here, at
/// the boundary, before building a path from one; the same boundary
/// discipline applies to [`is_valid_term_id`] for session ids and to argv
/// entries (built from the allowlisted profiles table, never from an
/// unvalidated client string).
pub fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// Server-to-client text frames (tag `t`, lowercase variant names, snake_case
/// fields). Unknown fields are tolerated on read so newer servers stay
/// readable by older clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum ServerFrame {
    /// Protocol and session handshake.
    Hello {
        /// Protocol name, e.g. [`PROTO`].
        proto: String,
        /// Session id.
        session: String,
        /// Stream epoch.
        epoch: String,
        /// Harness running in the session.
        harness: Harness,
        /// Bound session id, if any.
        bound_sid: Option<String>,
        /// The viewer id this socket joined the tap under (T18). The phone
        /// panel names it on its REST input calls so the tap can tell which
        /// device typed. Absent from older taps and omitted from the wire
        /// when `None`, so every older golden stays byte-identical.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viewer: Option<String>,
    },
    /// Terminal profile the viewer should apply.
    Profile {
        /// xterm version, e.g. `"6.0.0"`.
        xterm: String,
        /// Serialize version, e.g. `"0.14.0"`.
        serialize: String,
        /// Width table, e.g. `"unicode-graphemes@0.4.0"`.
        width: String,
        /// Image protocol version, e.g. `"0.9.0"`. Required on read: the
        /// TS decoder requires every field of a known frame (a missing
        /// field is a bad-frame on both sides).
        image: String,
        cols: u16,
        /// Grid rows.
        rows: u16,
        /// Scrollback lines.
        scrollback: u32,
        /// Whether scroll-on-erase-in-display is enabled.
        scroll_on_erase_in_display: bool,
        /// Cell width in pixels.
        cell_px_w: u16,
        /// Cell height in pixels.
        cell_px_h: u16,
        /// Viewer theme, if any (null until a theme ships).
        theme: Option<serde_json::Value>,
    },
    /// A stored image definition.
    Imagedef {
        /// Per-epoch marker sequence (0 for join-time defs).
        seq: u64,
        /// Image id.
        id: u32,
        /// Image generation.
        gen: u32,
        /// sha256 of the image bytes, as a hex64 key (see [`is_valid_sha256_hex`]).
        sha256: String,
        /// MIME type, e.g. `"image/png"`.
        mime: String,
        /// Image width in pixels.
        w: u32,
        /// Image height in pixels.
        h: u32,
        /// Image width in cells.
        cols: u16,
        /// Image height in cells.
        rows: u16,
        /// Stream position after which this definition applies.
        offset: u64,
    },
    /// Seed marker: buffered bytes from `offset` for `len` bytes.
    Seed {
        /// Absolute offset of the first buffered byte.
        offset: u64,
        /// Number of buffered bytes.
        len: u64,
    },
    /// Grid resize at a stream offset.
    Resize {
        /// Per-epoch marker sequence.
        seq: u64,
        /// Absolute offset of this event.
        offset: u64,
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
    },
    /// Grid size change with the giver and offset.
    Sizechanged {
        /// Per-epoch marker sequence.
        seq: u64,
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
        /// Who took the grid.
        by: String,
        /// Absolute offset of this event.
        offset: u64,
    },
    /// Graphics reset at a generation.
    Gfxreset {
        /// Per-epoch marker sequence.
        seq: u64,
        /// Image generation.
        gen: u32,
        /// Stream position after which this reset applies.
        offset: u64,
    },
    /// Session exit.
    Exit {
        /// Per-epoch marker sequence.
        seq: u64,
        /// Exit code, if any.
        code: Option<i32>,
        /// Absolute offset of this event.
        offset: u64,
    },
    /// Clipboard write from OSC 52, delivered per-viewer (never replayed).
    Clipboard {
        /// Stream position the write applies at.
        offset: u64,
        /// base64 payload.
        data_b64: String,
    },
    /// Frame-level error.
    Error {
        /// Machine-readable code.
        code: String,
        /// Human-readable message.
        msg: String,
    },
}

/// Client-to-server text frames (tag `t`). Unknown fields are rejected so a
/// typo never silently drops input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase", deny_unknown_fields)]
pub enum ClientFrame {
    /// Resume the stream from an absolute offset.
    Resumefrom {
        /// Absolute offset to resume from.
        offset: u64,
        /// Highest marker seq the client applied (0 if none).
        mseq: u64,
        /// Stream epoch the offset belongs to.
        epoch: String,
    },
    /// Request grid size.
    Takesize {
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
    },
    /// Terminal input bytes as a string. The tap has no input path: the
    /// runner's stream splice intercepts this frame and writes `data` to the
    /// stream's hidden tmux client instead of forwarding it.
    Input {
        /// Input data.
        data: String,
    },
    /// Keepalive probe.
    Ping {},
}

/// Largest legal stream offset: offsets are JS-safe integers (< 2^53).
pub const MAX_OFFSET: u64 = 1 << 53;

/// Error decoding a kb-term/1 frame (protocol error "bad-frame").
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    /// The frame is shorter than the 8-byte offset header.
    #[error("short binary frame")]
    ShortBinaryFrame,
    /// Malformed JSON or a frame without a string `t` discriminator.
    #[error("bad-frame: malformed frame")]
    MalformedJson,
    /// A header offset at or above 2^53.
    #[error("bad-frame: offset out of range")]
    OffsetOutOfRange,
    /// A malformed tap.sock envelope (zero length, bad kind, bad id).
    #[error("bad-frame: malformed envelope")]
    BadEnvelope,
}

/// Encode a binary frame: an 8-byte big-endian offset, then the payload.
pub fn encode_binary(offset: u64, payload: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(8 + payload.len());
    buf.extend_from_slice(&offset.to_be_bytes());
    buf.extend_from_slice(payload);
    buf
}

/// Decode a binary frame into its offset and payload.
///
/// An empty payload is valid; a frame under 8 bytes is an error, as is any
/// header offset at or above 2^53 (the wire protocol error "bad-frame").
pub fn decode_binary(frame: &[u8]) -> Result<(u64, &[u8]), WireError> {
    if frame.len() < 8 {
        return Err(WireError::ShortBinaryFrame);
    }
    let mut header = [0u8; 8];
    header.copy_from_slice(&frame[..8]);
    let offset = u64::from_be_bytes(header);
    if offset >= MAX_OFFSET {
        return Err(WireError::OffsetOutOfRange);
    }
    Ok((offset, &frame[8..]))
}

/// A decoded kb-term/1 text frame, any side, or an unknown `t`.
///
/// The decode is hand-written: parse to `serde_json::Value`, match on `t`,
/// deserialize the known variant. An unknown `t` yields `Unknown` holding
/// the raw input string; re-encode returns that exact string (internally
/// tagged enums cannot express this, and `Value` maps sort keys, so frames
/// are never re-serialised through `Value`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextFrame {
    /// A server-to-client frame.
    Server(ServerFrame),
    /// A client-to-server frame.
    Client(ClientFrame),
    /// A tap.sock control message (envelope kind 2).
    Control(ControlMessage),
    /// An unknown `t`: the raw input, re-encoded verbatim.
    Unknown(String),
}

/// Reject a text-frame `u64` offset/seq at or above 2^53, matching the TS
/// `reqUint` cap (`Number.MAX_SAFE_INTEGER`): both decoders reject the
/// same frames. The binary header already enforces this bound; text frames
/// must too (offsets are JS-safe integers, brief rule 1). Applies only to
/// known fields; tolerated unknown fields on server frames are ignored by
/// both sides as well.
fn check_js_safe(vals: &[u64]) -> Result<(), WireError> {
    for v in vals {
        if *v >= MAX_OFFSET {
            return Err(WireError::OffsetOutOfRange);
        }
    }
    Ok(())
}

/// Decode one kb-term/1 text frame (any side). Malformed JSON or a missing
/// string `t` is an error; an unknown `t` is `TextFrame::Unknown`. Known
/// frames with a `u64` offset/seq at or above 2^53 are
/// [`WireError::OffsetOutOfRange`], matching the TS side.
pub fn decode_text_frame(raw: &str) -> Result<TextFrame, WireError> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|_| WireError::MalformedJson)?;
    let t = value
        .get("t")
        .and_then(serde_json::Value::as_str)
        .ok_or(WireError::MalformedJson)?;
    match t {
        "hello" | "profile" | "imagedef" | "seed" | "resize" | "sizechanged" | "gfxreset"
        | "exit" | "clipboard" | "error" => {
            let frame: ServerFrame =
                serde_json::from_str(raw).map_err(|_| WireError::MalformedJson)?;
            check_server_offsets(&frame)?;
            Ok(TextFrame::Server(frame))
        }
        "resumefrom" | "takesize" | "input" | "ping" => {
            let frame: ClientFrame =
                serde_json::from_str(raw).map_err(|_| WireError::MalformedJson)?;
            if let ClientFrame::Resumefrom { offset, mseq, .. } = &frame {
                check_js_safe(&[*offset, *mseq])?;
            }
            Ok(TextFrame::Client(frame))
        }
        "viewer-open" | "viewer-close" | "typed" | "stats" => {
            let msg: ControlMessage =
                serde_json::from_str(raw).map_err(|_| WireError::MalformedJson)?;
            match &msg {
                ControlMessage::ViewerOpen {
                    resume: Some(r), ..
                } => {
                    check_js_safe(&[r.offset, r.mseq])?;
                }
                ControlMessage::Stats {
                    joins,
                    degraded_joins,
                    viewers,
                } => {
                    let mut vals = [0u64; 3];
                    let mut n = 0;
                    if let Some(v) = joins {
                        vals[n] = *v;
                        n += 1;
                    }
                    if let Some(v) = degraded_joins {
                        vals[n] = *v;
                        n += 1;
                    }
                    if let Some(v) = viewers {
                        vals[n] = *v;
                        n += 1;
                    }
                    check_js_safe(&vals[..n])?;
                }
                _ => {}
            }
            Ok(TextFrame::Control(msg))
        }
        _ => Ok(TextFrame::Unknown(raw.to_string())),
    }
}

/// Check every `u64` offset/seq/len on a decoded server frame is JS-safe.
fn check_server_offsets(frame: &ServerFrame) -> Result<(), WireError> {
    match frame {
        ServerFrame::Imagedef { seq, offset, .. } => check_js_safe(&[*seq, *offset]),
        ServerFrame::Seed { offset, len } => check_js_safe(&[*offset, *len]),
        ServerFrame::Resize { seq, offset, .. } => check_js_safe(&[*seq, *offset]),
        ServerFrame::Sizechanged { seq, offset, .. } => check_js_safe(&[*seq, *offset]),
        ServerFrame::Gfxreset { seq, offset, .. } => check_js_safe(&[*seq, *offset]),
        ServerFrame::Exit { seq, offset, .. } => check_js_safe(&[*seq, *offset]),
        ServerFrame::Clipboard { offset, .. } => check_js_safe(&[*offset]),
        ServerFrame::Hello { .. } | ServerFrame::Profile { .. } | ServerFrame::Error { .. } => {
            check_js_safe(&[])
        }
    }
}

/// Resume coordinates in a `viewer-open` control message. All three fields
/// are required on read, matching the TS validator (a partial nested
/// resume is a bad-frame on both sides).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeInfo {
    /// Absolute offset to resume from.
    pub offset: u64,
    /// Highest marker seq the viewer applied (0 if none).
    pub mseq: u64,
    /// Stream epoch the offset belongs to.
    pub epoch: String,
}

/// tap.sock control messages (envelope kind 2), relay <-> tap.
/// Unknown fields are rejected so a misspelled field never silently drops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ControlMessage {
    /// Open (or resume) a viewer session on the connection.
    ViewerOpen {
        /// Viewer id (the S->C bodies carry it as a prefix).
        viewer: String,
        /// Requested profile.
        profile: Profile,
        /// Resume coordinates, if any.
        resume: Option<ResumeInfo>,
        /// Most history lines a full join sends; absent = all the profile
        /// holds. A tap from before the field closes the connection on it
        /// (see `runner::stream::answered_tap`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history: Option<u32>,
    },
    /// Close a viewer session.
    ViewerClose {
        /// Viewer id.
        viewer: String,
    },
    /// Keystroke notification (no key content ever crosses here).
    Typed {
        /// Viewer id.
        viewer: String,
    },
    /// Test-mode stats request, or (with fields) the stats response.
    Stats {
        /// Completed joins, if a response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        joins: Option<u64>,
        /// Degraded joins, if a response.
        #[serde(
            default,
            rename = "degradedJoins",
            skip_serializing_if = "Option::is_none"
        )]
        degraded_joins: Option<u64>,
        /// Live viewers, if a response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viewers: Option<u64>,
    },
}

/// Viewer profile requested at `viewer-open` time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    /// Desktop profile (50k-line scrollback).
    Desktop,
    /// Phone profile (20k-line scrollback).
    Phone,
}

/// tap.sock envelope kind: text JSON.
pub const ENV_TEXT: u8 = 0;
/// tap.sock envelope kind: binary frame (with its 8-byte header).
pub const ENV_BINARY: u8 = 1;
/// tap.sock envelope kind: control JSON.
pub const ENV_CONTROL: u8 = 2;
/// Largest legal tap.sock envelope length, in bytes; the u32 length counts
/// the kind byte plus the body. The 1 MiB cap was added by round-1 review
/// (brief section 6 sets no cap of its own), raised by 512 in round 3 so the
/// largest deliverable clipboard envelope still fits: the withhold OSC 52
/// budget is 1 MiB of base64 plus the clipboard JSON (~56 bytes), the S->C
/// id prefix (<= 255 bytes) and the kind byte. Both language codecs reject
/// anything over it with [`WireError::BadEnvelope`] (the TS twin applies
/// this identical constant).
pub const MAX_ENVELOPE_LEN: usize = 1_048_576 + 512;

/// One decoded tap.sock envelope: `[u32 BE length][u8 kind][body]`, where
/// `length` counts the kind byte plus the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// Envelope kind (0, 1, or 2).
    pub kind: u8,
    /// Envelope body.
    pub body: Vec<u8>,
}

/// Encode one tap.sock envelope.
pub fn encode_envelope(kind: u8, body: &[u8]) -> Result<Vec<u8>, WireError> {
    if kind != ENV_TEXT && kind != ENV_BINARY && kind != ENV_CONTROL {
        return Err(WireError::BadEnvelope);
    }
    if 1 + body.len() > MAX_ENVELOPE_LEN {
        return Err(WireError::BadEnvelope);
    }
    let mut buf = Vec::with_capacity(4 + 1 + body.len());
    buf.extend_from_slice(&((1 + body.len()) as u32).to_be_bytes());
    buf.push(kind);
    buf.extend_from_slice(body);
    Ok(buf)
}

/// S->C body: `[u8 idlen][id utf8][frame]`.
pub fn s2c_body(id: &str, frame: &[u8]) -> Result<Vec<u8>, WireError> {
    let id_bytes = id.as_bytes();
    if id_bytes.len() > 255 {
        return Err(WireError::BadEnvelope);
    }
    let mut buf = Vec::with_capacity(1 + id_bytes.len() + frame.len());
    buf.push(id_bytes.len() as u8);
    buf.extend_from_slice(id_bytes);
    buf.extend_from_slice(frame);
    Ok(buf)
}

/// Parse an S->C body into the viewer id and the frame bytes.
pub fn parse_s2c_body(body: &[u8]) -> Result<(&str, &[u8]), WireError> {
    if body.is_empty() {
        return Err(WireError::BadEnvelope);
    }
    let id_len = usize::from(body[0]);
    if body.len() < 1 + id_len {
        return Err(WireError::BadEnvelope);
    }
    let id = std::str::from_utf8(&body[1..1 + id_len]).map_err(|_| WireError::BadEnvelope)?;
    Ok((id, &body[1 + id_len..]))
}

/// Streaming tap.sock envelope decoder. Feed bytes; get back every complete
/// envelope. A zero length, an oversize length (over
/// [`MAX_ENVELOPE_LEN`]), or a bad kind is `BadEnvelope`.
#[derive(Debug, Default)]
pub struct EnvelopeDecoder {
    buf: Vec<u8>,
}

impl EnvelopeDecoder {
    /// Create an empty decoder.
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    /// Push bytes; return every complete envelope now decodable.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Envelope>, WireError> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        loop {
            if self.buf.len() < 4 {
                break;
            }
            // The length can be validated as soon as its 4 bytes are
            // buffered: an oversize (or zero) claim fails here, before the
            // body is waited for (and never buffered).
            let mut hdr = [0u8; 4];
            hdr.copy_from_slice(&self.buf[..4]);
            let len = u32::from_be_bytes(hdr) as usize;
            if len == 0 {
                return Err(WireError::BadEnvelope);
            }
            if len > MAX_ENVELOPE_LEN {
                return Err(WireError::BadEnvelope);
            }
            if self.buf.len() < 4 + len {
                break;
            }
            let kind = self.buf[4];
            if kind != ENV_TEXT && kind != ENV_BINARY && kind != ENV_CONTROL {
                return Err(WireError::BadEnvelope);
            }
            out.push(Envelope {
                kind,
                body: self.buf[5..4 + len].to_vec(),
            });
            self.buf.drain(..4 + len);
        }
        Ok(out)
    }
}

/// Runner RPC request over runner.sock (tag `op`, snake_case).
/// Unknown fields are rejected so a misspelled field never silently drops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// List sessions.
    List {},
    /// Launch a new terminal session.
    Launch {
        /// Harness to run.
        harness: Harness,
        /// Extra argv entries, if any (callers validate argv entries at the
        /// boundary before use).
        argv: Option<Vec<String>>,
        /// Resume session id, if any.
        resume_sid: Option<String>,
        /// Working directory.
        cwd: String,
        /// Grid columns (`None` means the runner's default).
        #[serde(default)]
        cols: Option<u16>,
        /// Grid rows (`None` means the runner's default).
        #[serde(default)]
        rows: Option<u16>,
        /// Extra environment for the harness pane.
        #[serde(default)]
        env: Option<std::collections::BTreeMap<String, String>>,
        /// Exit keys used by the kill RPC (`None` means the default sequence).
        #[serde(default)]
        exit_keys: Option<Vec<String>>,
        /// Source session id of a cross-harness handoff: the pane runs
        /// `kb sessions handoff <id> --to <harness> --transplant --launch --cwd <cwd>`
        /// instead of the harness binary. Mutually exclusive with `resume_sid`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handoff_from: Option<String>,
        /// The harness's renderer. Absent means `classic`; callers send it
        /// only for `fullscreen`. Claude and omp only, and for Claude never
        /// with `handoff_from`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        renderer: Option<Renderer>,
        /// The look the terminal starts with (TERMLOOK): what the runner
        /// answers when the program asks for its colours. Absent means dark,
        /// told to nobody, as before the field. Callers send it, and
        /// `own_theme`, only when `launch_look` is listed in `capabilities`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look: Option<Look>,
        /// Leave the program's own theme setting alone. Without it a launch
        /// with a `look` starts Claude and omp on a theme that follows the
        /// terminal, for that session only.
        #[serde(default, skip_serializing_if = "is_false")]
        own_theme: bool,
        /// Reuse this terminal id for a RESUME launch (BPH-S1): a paused or
        /// ended terminal comes back under the id it had, so everything keyed
        /// on the id (pins, labels, deep links) survives. Accepted only with
        /// `resume_sid`, and only when no holder with that id exists;
        /// absent means the runner mints a fresh id. The request carries
        /// the id as its own session id (no numeric envelope id on the same
        /// line, see the module note). A runner that predates the field
        /// answers `bad-request`, so callers read `capabilities` from
        /// `ping` first and send it only when `launch_id` is listed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// Standing rules of the operator for the session: added to the
        /// harness's system prompt, never typed into it. Claude and omp only,
        /// at most [`MAX_RULES_BYTES`]. Callers send it only when
        /// `launch_rules` is listed in `capabilities`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rules: Option<String>,
        /// The model a FRESH session starts on, by the harness's own name for
        /// it ([`is_model_name`]); never with a resume or a handoff, which
        /// keep theirs. Absent means the harness's default. An older runner
        /// refuses the unknown field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Kill a session.
    Kill {
        /// Session id.
        id: String,
        /// Grace in seconds before the forced path runs (`None` means the default).
        #[serde(default)]
        grace_secs: Option<u64>,
    },
    /// Remove the leftovers of a stale entry, and nothing else (BPH-A4). The
    /// runner runs the kill's holder probe: when no server answers it reaps the
    /// socket, the session dir and the systemd units exactly as a kill of a
    /// stale entry does; when the holder answers it refuses with `not-stale`
    /// and touches nothing. It never sends a key and never stops a holder. A
    /// runner that predates the op answers `bad-request` (unknown variant
    /// `reap`), which a caller must treat as a refusal, never as a cue to
    /// fall back to `kill`.
    Reap {
        /// Session id.
        id: String,
    },
    /// Sample host memory pressure and every terminal's cgroup (BPH-S1).
    /// Without `detail_ids` the op reads only procfs and cgroupfs and starts
    /// no process; with it, the listed terminals are also asked for their tmux
    /// facts (last input, foreground command, panes, composer), one process
    /// each. A runner that predates the op answers `bad-request`.
    Memory {
        /// Terminals to add the tmux-derived facts for (absent: none).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail_ids: Option<Vec<String>>,
    },
    /// List the terminals that ended (BPH-S1): every `s/<id>/` that holds an
    /// exit record or a launch record and has no live holder. Reads files
    /// only: it starts no tmux client and no process.
    Ended {},
    /// The guarded graceful pause (BPH-S1): a guarded `kill`. Under the
    /// per-id lock the host-side guards are checked twice, a
    /// `state:"pausing"` exit record is created (first writer wins), late
    /// input is refused as `pausing`, the profile exit steps run, the
    /// whole holder is stopped and the record is finalised. A failed guard
    /// answers a typed `aborted:<guard>` error and changes nothing. The
    /// terminal's directory, launch record and exit record are KEPT.
    Pause {
        /// Session id.
        id: String,
        /// `paused_memory` or `paused_manual`; nothing else is accepted.
        reason: EndReason,
        /// `policy` or `operator`; nothing else is accepted.
        by: EndedBy,
        /// Grace in seconds before the forced path runs (clamped 0..=60).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grace_secs: Option<u64>,
        /// The guards to re-verify (absent: all of them, strictest values).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guards: Option<PauseGuards>,
        /// How long the session was idle, recorded for the exit record.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        idle_secs: Option<u64>,
        /// The harness session id to resume with (a plain token), recorded
        /// in the exit record so the runner side can resume on its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume_sid: Option<String>,
    },
    /// Resize the session grid.
    Resize {
        /// Session id.
        id: String,
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
    },
    /// Liveness probe.
    Ping {},
    /// Paste text into a session (through the tmux server, not the client).
    Paste {
        /// Session id.
        id: String,
        /// Viewer the paste is attributed to (must already exist).
        viewer: String,
        /// Text to paste.
        text: String,
    },
    /// Enter on the viewer's hidden client (caller supplies beat state).
    Enter {
        /// Session id.
        id: String,
        /// Viewer.
        viewer: String,
        /// Currently blocked (beat-derived).
        blocked: bool,
        /// The Enter comes from the composer.
        from_composer: bool,
    },
    /// Send input bytes or named keys to a viewer's hidden client.
    Keys {
        /// Session id.
        id: String,
        /// Viewer.
        viewer: String,
        /// Input payload.
        input: KeyInput,
    },
    /// Read session history.
    History {
        /// Session id.
        id: String,
    },
    /// Read a session.
    Read {
        /// Session id.
        id: String,
    },
    /// Take the grid size for a session.
    TakeSize {
        /// Session id.
        id: String,
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
        /// Who is taking the grid.
        owner: String,
        /// Override a foreign owner.
        #[serde(default)]
        force: bool,
    },
    /// Release the grid size for a session.
    ReleaseSize {
        /// Session id.
        id: String,
        /// The owner releasing the grid.
        owner: String,
    },
    /// Report the grid size and owner for a session.
    Grid {
        /// Session id.
        id: String,
    },
    /// Whether a session exists: its holder socket is there, answered with
    /// [`ExistsData`] and without asking the holder. True for exactly the
    /// sessions `list` shows, a stale one included. An older runner answers
    /// `bad-request` (unknown variant `exists`).
    Exists {
        /// Session id.
        id: String,
    },
    /// Write what the operator puts on a session: a label and a pin. They
    /// are options of its holder, so they live as long as the session does.
    /// An absent field is left as it is; the runner answers [`MetaData`],
    /// both values as they are afterwards. An older runner answers
    /// `bad-request` (unknown variant `set_meta`).
    SetMeta {
        /// Session id.
        id: String,
        /// The new label. The runner removes control and text-direction
        /// characters, trims it and cuts it at 40 characters; nothing left
        /// clears the label.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// The new pin.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pinned: Option<bool>,
    },
    /// Change the look of a running session (TERMLOOK) and tell its program
    /// once. The runner answers [`LookData`]; the look it already has
    /// changes nothing and tells nobody. Offered with `launch_look`.
    SetLook {
        /// Session id.
        id: String,
        /// The new look.
        look: Look,
    },
    /// Copy the session file of a conversation up to just before one of its
    /// messages, under the new id `to_sid` (see `runner::way`): the start of
    /// another way of it. The host's own `kb` makes it, beside the source, which
    /// is only read. Answers [`WayCopyData`]; the same request twice answers with
    /// the copy that is there. Offered with `ways`.
    Copy {
        /// The whole id of the source session.
        sid: String,
        /// The id of the copy: a lowercase UUID the caller chose.
        to_sid: String,
        /// The turn id (`t-` and 12 hex characters) of the message the copy ends
        /// before; absent for the whole conversation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
    },
    /// Change the conversation in a running terminal to `to_sid`: type
    /// `/resume <to_sid>` on its empty prompt, and Enter only when the prompt
    /// then holds exactly that (see `runner::way`). Claude Code and omp only. An
    /// answer says that it was typed, not that the conversation came up.
    Swap {
        /// Session id.
        id: String,
        /// The session of the same tool to open.
        to_sid: String,
    },
    /// The conversation `to_sid` came up in the terminal after a `swap`: what a
    /// pause or a start of the runner resumes from now on.
    Swapped {
        /// Session id.
        id: String,
        /// The session that is open now.
        to_sid: String,
    },
    /// Make ONE new folder for a new project (see `runner::folder`): never its
    /// parents, and never anything in a folder that is there already. The
    /// runner answers [`FolderData`], for a folder that was there too, so the
    /// same request twice does no harm. An older runner answers `bad-request`
    /// (unknown variant `make_folder`).
    MakeFolder {
        /// The folder it goes in: absolute, or `~` or `~/...` for the home
        /// folder of the runner's user. It must be there.
        parent: String,
        /// The name of the new folder: one name, no path.
        name: String,
        /// Also make an empty git repository in it.
        #[serde(default)]
        git: bool,
    },
    /// Where a folder stands in git, for a terminal that is about to start in it
    /// (see `runner::place`). READ-ONLY; the runner answers [`PlaceData`], and
    /// `not-found` for a folder that is not there. The rows of `list` carry the
    /// same facts as `place`. An older runner answers `bad-request` (unknown
    /// variant `place`).
    Place {
        /// The folder, absolute.
        cwd: String,
    },
    /// How many files under a folder have what no commit has, for a terminal that
    /// is closed and so has no `fs_changes`. READ-ONLY, with the git rules of
    /// that op; the runner answers [`ChangedData`], and `not-found` for a folder
    /// that is not there. No file is named. An older runner answers `bad-request`
    /// (unknown variant `changed`).
    Changed {
        /// The folder, absolute.
        cwd: String,
    },
    /// What a separate copy of the project `cwd` is in would be: whether one can
    /// be made, its name and what stays behind (see `runner::own_copy`).
    /// READ-ONLY; the runner answers [`CopyPlanData`]. An older runner answers
    /// `bad-request` (unknown variant `copy_plan`).
    CopyPlan {
        /// The folder a session was to start in, absolute.
        cwd: String,
        /// What the copy is called after; absent for the day.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Make a separate copy of the project `cwd` is in, on a new branch (see
    /// `runner::own_copy`). It only adds. The runner answers [`OwnCopyData`]
    /// after some seconds at most: `making` means ask again with the same words.
    /// The same `key` never makes a second copy. An older runner answers
    /// `bad-request` (unknown variant `make_copy`).
    MakeCopy {
        /// The folder a session was to start in, absolute.
        cwd: String,
        /// What the copy is called after; absent for the day.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The caller's own word for this one copy: 8 to 64 letters, digits
        /// and hyphens.
        key: String,
    },
    /// Read the address of a repository and say what a clone of it would be: its
    /// name, its folder, and whether a clone of it is there already (see
    /// `runner::from_repo`). READ-ONLY, asks no network. The runner answers
    /// [`CloneLookData`]. An older runner answers `bad-request` (unknown variant
    /// `clone_look`).
    CloneLook {
        /// The address as it was typed or copied.
        address: String,
        /// The folder it goes in, as for `make_folder`.
        parent: String,
        /// The name of the new folder; absent for the repository's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Clone a repository into a folder that is not there yet (see
    /// `runner::from_repo`). The runner answers [`CloneData`] after a moment; the
    /// clone goes on by itself and `clones` says how far it is. The same `key`
    /// never makes a second one. An older runner answers `bad-request` (unknown
    /// variant `make_clone`).
    MakeClone {
        /// The caller's own word for this one clone: 8 to 64 letters, digits
        /// and hyphens.
        key: String,
        /// The address as it was typed or copied.
        address: String,
        /// The folder it goes in, as for `make_folder`.
        parent: String,
        /// The name of the new folder. A taken one gets the next free one.
        name: String,
        /// Only the latest version, without the history before it.
        #[serde(default)]
        latest: bool,
        /// Also the repositories inside it (submodules).
        #[serde(default)]
        modules: bool,
        /// The tool of the session that starts in it afterwards.
        harness: String,
        /// How the caller will start that session. Kept, handed back once by
        /// [`CloneAct::Take`], never read here.
        launch: String,
        /// The first message for that session, kept until a page writes it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// The clones that run, and what became of those of the last two days. The
    /// runner answers [`ClonesData`]. READ-ONLY.
    Clones {},
    /// Do something with one clone. The runner answers [`CloneActData`];
    /// `not-found` when it knows no such clone.
    CloneAct {
        /// The key it was made with.
        key: String,
        /// What to do.
        act: CloneAct,
    },
    /// The repositories of the person the host's `gh` is signed in as, the last
    /// changed first. The runner answers [`MyReposData`]. READ-ONLY; asks GitHub.
    MyRepos {},
    /// Search one text in the screen and the scroll-back of every session,
    /// behind a full-screen program too (SEARCH). READ-ONLY and bounded: the runner answers
    /// [`SearchData`], which says how many sessions it did not get to. An
    /// older runner answers `bad-request` (unknown variant `search`).
    Search {
        /// A plain text, compared without regard to case: 2 to 200
        /// characters, no control character.
        text: String,
    },
    /// Open a hidden input client for a viewer.
    ViewerOpen {
        /// Session id.
        id: String,
        /// Viewer id.
        viewer: String,
    },
    /// Close a viewer's hidden client.
    ViewerClose {
        /// Session id.
        id: String,
        /// Viewer id.
        viewer: String,
    },
    /// Fetch media by sha256.
    Media {
        /// sha256 of the media bytes, as a hex64 key (see [`is_valid_sha256_hex`]).
        sha256: String,
    },
    /// Store one picture the operator picked on a phone (T18). The request
    /// line is followed on the same connection by exactly `len` raw bytes
    /// (never base64); the runner answers one envelope line carrying
    /// [`UploadData`]. `len` above the runner's cap is refused WITHOUT
    /// reading the body, and the connection closes.
    Upload {
        /// Session id.
        id: String,
        /// The mime type the client declared; the sniffed type is truth and
        /// must agree.
        mime: String,
        /// Number of raw bytes that follow the request line.
        len: u64,
    },
    /// Open a chunked upload of any file type (FXRUN). Reads no body. The
    /// runner answers [`UploadBeginData`]; the declared `size` is reserved
    /// against the session's `up/` quota until commit or abort.
    UploadBegin {
        /// Session id.
        id: String,
        /// The client's file name (only its slugged stem and extension are used).
        name: String,
        /// The mime type the client declared (informational, except that a
        /// declared `image/*` must agree with the bytes).
        mime: String,
        /// Total bytes the upload will carry.
        size: u64,
    },
    /// Append one chunk to an open upload. The request line is followed on
    /// the same connection by exactly `len` raw bytes; the runner answers
    /// [`UploadAppendData`]. `offset` must equal the bytes received so far.
    UploadAppend {
        /// Session id.
        id: String,
        /// The runner-minted upload token (32 lowercase hex).
        upload: String,
        /// Bytes received so far (the chunk's start offset).
        offset: u64,
        /// Number of raw bytes that follow the request line.
        len: u64,
    },
    /// Finish an upload: hash, classify, name and atomically place the
    /// file. The runner answers [`FileData`].
    UploadCommit {
        /// Session id.
        id: String,
        /// The runner-minted upload token.
        upload: String,
    },
    /// Drop an open upload (idempotent; an unknown token is `ok`).
    UploadAbort {
        /// Session id.
        id: String,
        /// The runner-minted upload token.
        upload: String,
    },
    /// Remove one stored file of a running session's upload area (FILEDELETE).
    /// `name` is the stored name, never a path. The runner answers
    /// [`UploadRemoveData`]. A runner that predates it answers `bad-request`
    /// (unknown variant) and does not list the capability `file_delete`.
    UploadRemove {
        /// Session id.
        id: String,
        /// The stored file name, as `fs_ls` lists it.
        name: String,
    },
    /// List one directory of a session's working area (FXLS). `root` is
    /// `cwd` (the launch-recorded working directory), `up` (the session's
    /// upload area) or `browse:<n>` (BROWSEROOT); `path` is relative to it, or absolute and then required
    /// to name a location under that root. The runner answers [`FsLsData`].
    FsLs {
        /// Session id.
        id: String,
        /// `cwd` or `up`.
        root: String,
        /// Directory, relative to the root (empty = the root itself).
        path: String,
        /// BROWSEROOT: the operator-configured extra browse roots (absolute
        /// paths) that a `root` of `browse:<n>` indexes into. Omitted from
        /// the wire when empty, so a request without extra roots is
        /// byte-identical to one from before the key existed.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        browse_roots: Vec<String>,
    },
    /// Read one chunk of a regular file of a session's working area (FXLS).
    /// The runner answers a header carrying [`FsGetData`] followed on the
    /// same connection by exactly `len` raw bytes (the `media` framing).
    FsGet {
        /// Session id.
        id: String,
        /// `cwd` or `up`.
        root: String,
        /// File, relative to the root or absolute under it.
        path: String,
        /// Start offset of the chunk.
        offset: u64,
        /// Bytes wanted (at most the chunk cap; clipped at end of file).
        len: u64,
        /// BROWSEROOT: as on `fs_ls`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        browse_roots: Vec<String>,
    },
    /// Unified diff of one file of a session's launch working directory
    /// against HEAD (CHGDIFF). READ-ONLY: the runner resolves `path` strictly
    /// inside the launch cwd, runs git with a fixed argv and answers
    /// [`FsDiffData`] (an expected state is an `ok` reply, never an error).
    FsDiff {
        /// Session id.
        id: String,
        /// File, relative to the launch cwd or absolute under it.
        path: String,
        /// What the file is compared with. Absent: HEAD, and a file git does
        /// not track is only named (`untracked`). Given: such a file comes
        /// with its whole text as added lines. An older runner answers
        /// `bad-request` (unknown field `base`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<FsBase>,
        /// The id of a copy (`fs_copies`): `path` is relative to its folder
        /// then. Absent: the launch cwd. An older runner answers
        /// `bad-request` (unknown field `copy`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copy: Option<String>,
    },
    /// Every changed file of a session's launch working directory, each with
    /// its line counts and without its text. READ-ONLY, with the containment
    /// and the git rules of `fs_diff`; the runner answers [`FsChangesData`].
    /// An older runner answers `bad-request` (unknown variant `fs_changes`).
    FsChanges {
        /// Session id.
        id: String,
        /// What the folder is compared with.
        base: FsBase,
        /// As on `fs_diff`: the folder of a copy instead of the launch cwd.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copy: Option<String>,
    },
    /// The copies (git worktrees) of the repository a session's launch working
    /// directory is in, the main folder among them. READ-ONLY: the list is
    /// git's own; the runner answers [`FsCopiesData`]. An older runner answers
    /// `bad-request` (unknown variant `fs_copies`).
    FsCopies {
        /// Session id.
        id: String,
    },
    /// Regular files modified in a session's launch working directory since
    /// the session started (FILERECENT): a depth-3, newest-first walk under
    /// the same contained root as `fs_ls`. READ-ONLY; the runner answers
    /// [`FsRecentData`]. An older runner answers `bad-request` (unknown
    /// variant `fs_recent`).
    FsRecent {
        /// Session id.
        id: String,
    },
    /// Read one document below the folder a session worked in, whether or not
    /// that session still has a terminal (KEEPPLANS). `cwd` is what the capture
    /// of the session recorded; it is resolved and refused as a browse root
    /// is, and `path` is opened beneath it as by `fs_get`, hard denies
    /// included. Only a Markdown or HTML file of at most 8 MiB is read, whole.
    /// READ-ONLY; the runner answers a header carrying [`FsGetData`] followed
    /// on the same connection by exactly `len` raw bytes. An older runner
    /// answers `bad-request` (unknown variant `fs_doc`).
    FsDoc {
        /// The folder, absolute.
        cwd: String,
        /// The document, relative to that folder.
        path: String,
    },
    /// Which harness session each terminal hosts, as the RUNNER can attest
    /// it (DISPREBIND): for every listed terminal the runner reads the
    /// harness's own per-process record and answers [`TermSessionEntry`]s.
    /// Claude and omp (OMPATTEST); every other terminal carries `session_id: null`.
    /// READ-ONLY, no arguments. An older runner answers `bad-request`
    /// (unknown variant `term_sessions`).
    TermSessions {},
    /// Which live program on this host holds which session, for Claude and
    /// omp, inside and outside kb's terminals; the runner answers
    /// [`SessionHoldersData`]. READ-ONLY, no arguments, nothing is stopped or
    /// written. What cannot be read is said (`unclear`, `unread`): no holder in
    /// the answer means "nobody" only when neither covers the session. An older
    /// runner answers `bad-request` (unknown variant `session_holders`) and
    /// does not list the capability `holders`.
    SessionHolders {},
    /// Whether the program outside kb's terminals that holds a session of
    /// Claude or omp could be ended now; the runner answers
    /// [`OutsideCheckData`]. READ-ONLY. Every reason against it is an error
    /// `outside:<word>` (`runner::outside::No`), and what cannot be read is
    /// one. It does not know whether something the session started still runs:
    /// the caller does. An older runner answers `bad-request` (unknown variant
    /// `outside_check`) and does not list the capability `outside_end`.
    OutsideCheck {
        /// `claude` or `omp`; any other is `bad-request`.
        harness: Harness,
        /// The harness session id (a plain token; never a path).
        session_id: String,
    },
    /// End that program, after the person said yes: the runner proves
    /// everything again, twice, sends one `SIGTERM` and waits at most 15
    /// seconds. It never sends `SIGKILL`. The answer, [`OutsideEndData`], comes
    /// after about 20 seconds at the latest. An error `outside:<word>` means
    /// that no signal was sent. A caller that hangs up before the signal stops
    /// nothing.
    OutsideEnd {
        /// `claude` or `omp`; any other is `bad-request`.
        harness: Harness,
        /// The harness session id (a plain token; never a path).
        session_id: String,
        /// `seen` of the `outside_check` the person's question was built on.
        seen: String,
    },
    /// How much of each plan signed in on this host is used, and when it
    /// resets. The runner runs one fixed command (`omp usage --json
    /// --redact`), at most once in five minutes however many ask, and
    /// answers [`UsageLimitsData`]. READ-ONLY, no arguments. A host without
    /// omp, a command that fails and the off switch are states of an `ok`
    /// reply. An older runner answers `bad-request` (unknown variant
    /// `usage_limits`).
    UsageLimits {},
    /// The queue of heavy jobs (`kb-term turn`): who runs and who waits, in
    /// order. The queue is a folder of files that the jobs keep themselves; the
    /// runner reads it. READ-ONLY, no arguments; the answer is [`TurnsData`]. An
    /// older runner answers `bad-request` (unknown variant `turns`).
    Turns {},
    /// Let one waiting job go first, or end a job. The runner writes the wish
    /// into the job's ticket and the job's own process carries it out. The
    /// answer is [`TurnsData`] as it is then; `not-found` when the job is gone.
    TurnAct {
        /// The job's id (a ticket, not a terminal).
        id: String,
        /// What to do.
        act: TurnAct,
    },
    /// Read the in-progress transcript of a harness session on the host
    /// (TAILCORE): the Conversation tail's source. Claude and omp (OMPTAIL).
    /// The runner resolves
    /// `<claude root>/projects/<slug(cwd)>/<session_id>.jsonl`, or omp's
    /// `<omp root>/sessions/<bucket(cwd)>/<timestamp>_<session_id>.jsonl`
    /// (bounded glob fallback) with the kernel's containment, and answers
    /// [`FsTailData`]. `from = None` is a backward window of `max_bytes`
    /// (at most 16 MiB); `from = Some(offset)` is a delta (at most 512 KiB)
    /// that only counts while `inode` still matches the file. READ-ONLY. An
    /// older runner answers `bad-request` (unknown variant `fs_tail`).
    FsTail {
        /// Harness; `claude` and `omp` are served, any other is
        /// `bad-request` (as `omp` is on a runner that predates OMPTAIL).
        harness: Harness,
        /// The harness session id (a plain token; never a path).
        session_id: String,
        /// The session's working directory (derives the project folder or
        /// bucket name; empty means "look in every such folder").
        cwd: String,
        /// Resume offset of an earlier read, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<u64>,
        /// The inode the earlier read saw (a changed inode = a replaced file).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inode: Option<u64>,
        /// Byte budget of a backward window (clamped to 16 MiB).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<u64>,
        /// Read one file beside the transcript instead of the transcript
        /// itself (AGENTS). Absent from the wire when `None`, so a request
        /// for the transcript is what it was before the field existed. An
        /// older runner refuses the unknown field: it can never answer the
        /// main transcript by mistake.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        side: Option<FsSide>,
    },
    /// List the files that a session's agents write beside its transcript
    /// (AGENTS); the runner answers [`FsAgentsData`]. It finds the transcript
    /// as `fs_tail` does, looks only for the fixed shapes of
    /// [`FsAgentFileKind`] and parses none of the files. READ-ONLY. A session
    /// without agents is an empty list, never an error; one whose transcript
    /// is not on this host is `not-found`. An older runner answers
    /// `bad-request` (unknown variant `fs_agents`).
    FsAgents {
        /// Harness; `claude` and `omp` are served, any other is `bad-request`.
        harness: Harness,
        /// The harness session id (a plain token; never a path).
        session_id: String,
        /// The session's working directory, as in `fs_tail`.
        cwd: String,
    },
    /// Run ONE command line on the host, in a session's launch working
    /// directory, outside the harness (EXEC). The runner starts
    /// `<shell> -c <command>` with the pane's allow-listed environment, no
    /// terminal and no stdin, and answers [`ExecData`] once the command
    /// ends or its deadline passes. An expected outcome (a non-zero exit, a
    /// timeout, a missing shell, both slots taken) is an `ok` reply, never
    /// an error; only an invalid `command` (`bad-request`) or an unknown
    /// session is refused. The runner applies limits, not authorization:
    /// the daemon decides who may ask. An older runner answers
    /// `bad-request` (unknown variant `exec`).
    Exec {
        /// Session id.
        id: String,
        /// The command line: not empty after trimming, at most 2000 bytes,
        /// one line (no control character other than tab).
        command: String,
        /// The shell that runs it.
        shell: ExecShell,
        /// Wall-clock limit in seconds (default 30, clamped to 1..=120).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
    /// Tell the tap that `viewer` just typed (T18). The phone's composer,
    /// key bar and choice bar travel over REST, not the WebSocket, so the
    /// relay reports the typing device here; the tap releases an OSC 52
    /// clipboard write only to a viewer that typed in the last 10 s.
    Typed {
        /// Session id.
        id: String,
        /// The viewer id the WebSocket `hello` frame gave that panel.
        viewer: String,
    },
    /// Open a byte-stream relay to a session's tap (kb-server's
    /// WebSocket upstream). This op never returns as an ordinary RPC:
    /// the server answers the request line with the standard
    /// `{"status":"ok","data":{...}}` envelope, then splices tap.sock
    /// envelopes verbatim on the SAME connection until either side
    /// closes. `from` is the absolute byte offset the caller wants to
    /// resume from (`None` = a full join); the tap decides resume vs
    /// full join. `epoch` is the tap stream epoch the offset belongs to
    /// (the `hello.epoch` the client last saw) and `mseq` the newest
    /// marker sequence it applied; both are optional and only meaningful
    /// with `from`. Absent `epoch` is the empty epoch, which the tap
    /// never matches (a full join), exactly the pre-FXEPOCH behaviour.
    /// `profile` says how many history lines the viewer keeps, and
    /// `history` how many of those it wants now.
    Stream {
        /// Session id.
        id: String,
        /// Resume offset, if any.
        #[serde(default)]
        from: Option<u64>,
        /// Tap stream epoch `from` belongs to (see [`is_valid_epoch`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        epoch: Option<String>,
        /// Newest marker sequence the client applied (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mseq: Option<u64>,
        /// Most history lines a full join sends; absent = all the profile
        /// holds. It counts with `from` too: a resume may still end in a
        /// full join.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history: Option<u32>,
        /// The viewer's profile (`None` = desktop).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<Profile>,
    },
    /// How the browser of a terminal is (BROWSER). READ-ONLY; it starts none.
    /// This op, `browser_take`, `browser_give`, `browser_input`, `browser_keep`
    /// and `browser_forget` answer the types of the same name; a refusal is a
    /// [`BrowserRefusal`]. An older runner answers `bad-request` (unknown
    /// variant) and does not list the capability [`BROWSER_CAPABILITY`].
    BrowserStatus {
        /// Session id.
        id: String,
    },
    /// The person drives from now on: the agent's calls end and new ones are
    /// refused. Answers [`BrowserTakeData`]. It ends an earlier hold.
    BrowserTake {
        /// Session id.
        id: String,
        /// The view that asked ([`BrowserViewData`]), so that it knows itself.
        view: String,
    },
    /// Empty the password fields and let the agent in again. Answers
    /// [`BrowserGiveData`].
    BrowserGive {
        /// Session id.
        id: String,
        /// The hold of the take.
        hold: Hidden,
    },
    /// What the person did, in order. Answers [`BrowserInputData`].
    BrowserInput {
        /// Session id.
        id: String,
        /// The hold of the take.
        hold: Hidden,
        /// Number of the batch, from 1 at each take. The number of the batch
        /// before is answered again and done only once.
        seq: u64,
        /// The page the person saw ([`BrowserPage::n`]).
        page: u32,
        /// 1 to [`BROWSER_EVENTS_MAX`] events.
        events: Vec<BrowserEvent>,
    },
    /// Keep the logins of this browser for its project, or not. Answers
    /// [`BrowserStatus`].
    BrowserKeep {
        /// Session id.
        id: String,
        /// Whether they stay when the browser closes.
        keep: bool,
    },
    /// Close the browser and delete its logins, the kept ones of the project
    /// too. Answers [`BrowserStatus`].
    BrowserForget {
        /// Session id.
        id: String,
    },
    /// Watch: like `stream` the last request of its connection. After the ok
    /// envelope with [`BrowserViewData`] both sides send envelopes of
    /// [`ENV_TEXT`] ([`BrowserServerFrame`], [`BrowserClientFrame`]) and, runner
    /// to page, of [`ENV_BINARY`] (a picture, see [`encode_browser_frame`]). The
    /// bodies carry no viewer id. Pictures are made only while one is open.
    BrowserView {
        /// Session id.
        id: String,
        /// The room for the picture ([`BROWSER_VIEW_PX`]).
        w: u16,
        /// Its height.
        h: u16,
    },
    /// Whether programs of these names are on the PATH of a run (RUNS).
    /// READ-ONLY and names only: 1 to [`RUN_NAMES_MAX`] that satisfy
    /// [`is_run_name`]. Answers [`RunProgramsData`]. An older runner answers
    /// every `run_*` op with `bad-request` (unknown variant) and does not list
    /// the capability [`RUNS_CAPABILITY`]; a refusal is a [`RunRefusal`].
    RunPrograms {
        /// The names.
        names: Vec<String>,
    },
    /// Run commands in a small terminal of their own, in the launch folder of a
    /// session and outside its harness: in order, in ONE shell, up to the first
    /// that fails. Answers [`RunData`]. That terminal is in no listing, search,
    /// record or capture; only the `run_*` ops reach it.
    RunStart {
        /// Session id.
        id: String,
        /// The key of the block ([`is_run_block`]).
        block: String,
        /// The shell.
        shell: ExecShell,
        /// The one step is a script and may have more than one line.
        script: bool,
        /// The exact texts, in order.
        steps: Vec<Hidden>,
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
        /// Light or dark.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look: Option<Look>,
    },
    /// The runs of a session. READ-ONLY. Answers [`RunsData`]. The session need
    /// not be there any more.
    RunList {
        /// Session id.
        id: String,
    },
    /// Go on in the shell of a run whose command failed. Answers [`RunData`].
    RunGo {
        /// Session id.
        id: String,
        /// The run.
        run: String,
        /// The number of the first command to run, from [`RunData::go_on`] on.
        from: u32,
        /// The texts of that one and of all after it, as they were confirmed.
        steps: Vec<Hidden>,
    },
    /// Stop a run: Ctrl-C into its terminal, then signals. Answers [`RunData`].
    RunStop {
        /// Session id.
        id: String,
        /// The run.
        run: String,
    },
    /// Stop a run if it is at work, and forget it with its output. Answers
    /// [`RunCloseData`].
    RunClose {
        /// Session id.
        id: String,
        /// The run.
        run: String,
    },
    /// Give the terminal of a run another size.
    RunSize {
        /// Session id.
        id: String,
        /// The run.
        run: String,
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
    },
    /// The end of the output of a run. READ-ONLY. Answers [`RunTextData`].
    RunText {
        /// Session id.
        id: String,
        /// The run.
        run: String,
    },
    /// `stream` for the terminal of a run: the same frames, both ways, and like
    /// it the last request of its connection.
    RunStream {
        /// Session id.
        id: String,
        /// The run.
        run: String,
        /// As in `stream`.
        #[serde(default)]
        from: Option<u64>,
        /// As in `stream`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        epoch: Option<String>,
        /// As in `stream`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mseq: Option<u64>,
        /// As in `stream`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history: Option<u32>,
        /// As in `stream`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<Profile>,
    },
}

/// Every runner RPC op name (the snake_case serde tags of [`Request`]), in
/// declaration order. `kb-termd --ops` prints exactly this list so a doctor can
/// ask a runner what it answers without calling its socket. A test derives the
/// real names from serde and fails when a variant is added without updating
/// this list, so adding an op means adding it here.
pub const RUNNER_OPS: &[&str] = &[
    "list",
    "launch",
    "kill",
    "reap",
    "memory",
    "ended",
    "pause",
    "resize",
    "ping",
    "paste",
    "enter",
    "keys",
    "history",
    "read",
    "take_size",
    "release_size",
    "grid",
    "exists",
    "set_meta",
    "set_look",
    "copy",
    "swap",
    "swapped",
    "make_folder",
    "place",
    "changed",
    "copy_plan",
    "make_copy",
    "clone_look",
    "make_clone",
    "clones",
    "clone_act",
    "my_repos",
    "search",
    "viewer_open",
    "viewer_close",
    "media",
    "upload",
    "upload_begin",
    "upload_append",
    "upload_commit",
    "upload_abort",
    "upload_remove",
    "fs_ls",
    "fs_get",
    "fs_diff",
    "fs_changes",
    "fs_copies",
    "fs_recent",
    "fs_doc",
    "term_sessions",
    "session_holders",
    "outside_check",
    "outside_end",
    "usage_limits",
    "turns",
    "turn_act",
    "fs_tail",
    "fs_agents",
    "exec",
    "typed",
    "stream",
    "browser_status",
    "browser_take",
    "browser_give",
    "browser_input",
    "browser_keep",
    "browser_forget",
    "browser_view",
    "run_programs",
    "run_start",
    "run_list",
    "run_go",
    "run_stop",
    "run_close",
    "run_size",
    "run_text",
    "run_stream",
];

/// What a newer runner can do beyond the base op set, listed on the `ping`
/// reply as `capabilities` (BPH-S1). A caller reads this before sending
/// anything an older runner would refuse: `launch_id` (a `launch` may carry
/// `id`), `launch_look` (a `launch` may carry `look` and `own_theme`, and
/// `set_look` is there), `memory`, `ended` and `pause` (the ops of that name), and
/// `exit_records` (the listing carries `ended` and `unresponsive`), and
/// `launch_rules` (a `launch` may carry `rules`), and `agents` (`fs_agents`,
/// and `fs_tail` may carry `side`), and `holders` (`session_holders`), and `ways`
/// (`copy`, `swap` and `swapped`; the host's `kb` may still be too old, which
/// `copy` says as `copy:too_old`), and `outside_end` (`outside_check` and
/// `outside_end`; not listed on a kernel without pidfd), and `browser` (the
/// `browser_*` ops), and `file_delete` (`upload_remove`), and `runs` (the `run_*`
/// ops). An older runner answers `ping` without the key,
/// which reads as "none of these".
pub const RUNNER_CAPABILITIES: &[&str] = &[
    "launch_id",
    "launch_look",
    "memory",
    "ended",
    "pause",
    "exit_records",
    "launch_rules",
    "agents",
    "holders",
    "ways",
    "outside_end",
    BROWSER_CAPABILITY,
    "file_delete",
    RUNS_CAPABILITY,
];

/// `manager` on the `ping` reply: the user manager the terminals are units of.
/// When it ends they all end, without a restart of the machine. Absent when the
/// runner is not under one, and from an older runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerManager {
    /// Its pid and its start in clock ticks. A caller compares it and reads
    /// nothing from it.
    pub id: String,
    /// When it began, unix seconds, if the host says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_unix: Option<i64>,
}

/// Longest `rules` of a launch.
pub const MAX_RULES_BYTES: usize = 16 * 1024;

/// A model's name as the harnesses take it: `opus`, `claude-opus-5-6`,
/// `openai-codex/gpt-6-luna:high`, `sonnet[1m]`. It becomes one argument, so it
/// starts with a letter or a digit: never an option.
pub fn is_model_name(name: &str) -> bool {
    (1..=120).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/@[]-".contains(&b))
}

/// The runner ops the Files tab's Changes and Recent views need beyond the
/// base set. `kb doctor --hooks` checks that a local runner lists both; the
/// kb CLI has no kb-term dependency, so its copy of this array is pinned by a
/// text test below.
pub const FILES_TIER_OPS: [&str; 2] = ["fs_diff", "fs_recent"];

/// The `--ops` listing: one op per line.
pub fn ops_listing() -> String {
    let mut out = String::new();
    for op in RUNNER_OPS {
        out.push_str(op);
        out.push('\n');
    }
    out
}

/// Key input for the `keys` RPC (kind-tagged; unknown fields rejected).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum KeyInput {
    /// Raw bytes, base64-encoded (written verbatim).
    Bytes {
        /// Base64 of the bytes (4 KiB decoded cap per call).
        bytes_b64: String,
    },
    /// Named keys from the closed table.
    Named {
        /// Key names.
        named: Vec<String>,
    },
}

/// Runner RPC response over runner.sock (tag `status`, lowercase).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum Response {
    /// Success with a payload. `List` puts `SessionInfo` entries in `data`
    /// as an array.
    Ok {
        /// Response payload.
        data: serde_json::Value,
    },
    /// Failure.
    Err {
        /// Machine-readable code.
        code: String,
        /// Human-readable message.
        message: String,
    },
}

/// Success payload for `viewer_open` / `viewer_close` (`{"viewer": ...}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerData {
    /// The viewer id.
    pub viewer: String,
}

/// Success payload for `paste` (`{"paste_only": ..., "bracketed": ...}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteData {
    /// Whether the text starts with `/` or `@`.
    pub paste_only: bool,
    /// Whether bracketed paste was on in the pane.
    pub bracketed: bool,
}

/// Grid result for `take_size` / `grid` (`{"cols", "rows", "owner"}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridData {
    /// Grid columns.
    pub cols: u16,
    /// Grid rows.
    pub rows: u16,
    /// Grid owner, if any.
    pub owner: Option<String>,
}

/// Success payload for `copy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WayCopyData {
    /// The tool whose file it is.
    pub harness: Harness,
    /// The id of the copy.
    pub session_id: String,
    /// The last message both have, if any row has a name.
    pub message_key: Option<String>,
    /// The copy ends before a turn that was going on at the message.
    pub from_last_step: bool,
    /// The copy was there already.
    pub reused: bool,
}

/// Success payload for `exists` (`{"exists": ...}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistsData {
    /// Whether the session's holder socket is there.
    pub exists: bool,
}

/// Success payload for `set_meta` (`{"label": ..., "pinned": ...}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaData {
    /// The label, if any.
    pub label: Option<String>,
    /// Whether the session is pinned.
    pub pinned: bool,
}

/// `Request::SetLook` answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookData {
    /// The look the session has now.
    pub look: Look,
    /// Whether it had another one before.
    pub changed: bool,
}

/// What became of the git repository a [`Request::MakeFolder`] asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderGit {
    /// None was asked for, or the folder was there already.
    Off,
    /// There is an empty one.
    Made,
    /// The folder was made, and git failed or is not installed.
    Failed,
}

/// `Request::MakeFolder` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderData {
    /// The absolute path of the folder.
    pub path: String,
    /// `false`: it was there already, and nothing was changed.
    pub created: bool,
    /// The git repository in it.
    pub git: FolderGit,
}

/// `Request::Changed` answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedData {
    /// How many. Absent in no repository, and when they are too many to count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<u32>,
}

/// Whether a separate copy of a project can be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CopyPlanState {
    /// It can.
    Ready,
    /// This host has no git.
    NoGit,
    /// The folder is in no repository, or in a bare one.
    NotARepo,
    /// The repository has no commit yet.
    NoCommit,
    /// It has other repositories in it (submodules).
    Submodules,
    /// It has no main folder with its `.git` in it.
    NoMain,
}

/// `Request::CopyPlan` answer. Only `ready` has the other facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyPlanData {
    /// Whether one can be made.
    pub state: CopyPlanState,
    /// The main folder of the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<String>,
    /// The name the copy and its branch would have now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The branch the main folder is on; absent when it is on none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Changed files in the main folder that no commit has. Absent when they
    /// could not be counted in time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<u32>,
}

/// How far a separate copy is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OwnCopyState {
    /// Not ready yet: ask again.
    Making,
    /// It is there.
    Made,
    /// It will not be: `why` says the reason, `folder` what was left.
    Failed,
}

/// Why a separate copy was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OwnCopyWhy {
    /// None can be made of this project (any more).
    NotPossible,
    /// Where the copies go is a link or a file.
    Blocked,
    /// There is no permission to write there.
    Denied,
    /// The disk is full.
    Full,
    /// It took too long.
    Slow,
    /// The runner stopped while it was made.
    Stopped,
    /// Git or the disk failed.
    Failed,
}

/// `Request::MakeCopy` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnCopyData {
    /// How far it is.
    pub state: OwnCopyState,
    /// The folder of the copy. With `failed`: what was made of it and left as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Where a session starts in it: the same folder of the project as was asked
    /// for, when the copy has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Its new branch, which is its name too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The branch it was made from; absent when the main folder was on none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The project's `CLAUDE.local.md` went along.
    #[serde(default)]
    pub local_notes: bool,
    /// Only with `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<OwnCopyWhy>,
}

/// What `clone_look` made of an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloneLookState {
    /// It can be cloned, as far as the address says.
    Ready,
    /// There is a password or a token in it: it is taken without one only.
    Password,
    /// It is neither https nor ssh.
    Protocol,
    /// It is no address of a repository.
    BadAddress,
    /// This host has no git.
    NoGit,
}

/// `Request::CloneLook` answer. Only `ready` has the other facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneLookData {
    /// What the address is.
    pub state: CloneLookState,
    /// The repository to read: `owner/name` on GitHub, else with its host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The name the folder would have now: the one asked for, or the next free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// That folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The name asked for, when something is there already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
    /// A folder in the same place that is a clone of this repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub there: Option<String>,
    /// The branch the address leads to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The pull request the address leads to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull: Option<u32>,
}

/// How far a clone is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloneState {
    /// It runs.
    Making,
    /// The folder is there.
    Made,
    /// It is not: `why` says the reason.
    Failed,
}

/// What a clone that runs is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloneStep {
    /// The server is asked and gets ready.
    Asking,
    /// The files come over the network.
    Getting,
    /// They are put together.
    Unpacking,
    /// They are written into the folder.
    Writing,
}

/// Why there is no clone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloneWhy {
    /// There is no such repository, or no access to it.
    NotFound,
    /// The server took no key of this host.
    NoKey,
    /// This host never spoke with that server and nobody confirmed it.
    UnknownHost,
    /// The branch or pull request of the address is not there.
    NoBranch,
    /// The disk is full, or would be.
    Full,
    /// It is larger than kb takes.
    TooBig,
    /// It took too long.
    Slow,
    /// The network or the server failed.
    Network,
    /// There is no permission to write there.
    Denied,
    /// This host has no git.
    NoGit,
    /// A repository inside it could not be had.
    Modules,
    /// Somebody pressed Stop.
    Stopped,
    /// The runner was stopped meanwhile.
    Interrupted,
    /// Git failed otherwise.
    Failed,
}

/// One clone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneData {
    /// The caller's word for it.
    pub key: String,
    /// How far it is.
    pub state: CloneState,
    /// The repository to read.
    pub label: String,
    /// Its address, never with a password.
    pub address: String,
    /// The tool that starts in it.
    pub harness: String,
    /// The folder; absent when there is none (any more).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The branch it is on, when the address named one or a pull request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Only the latest version was asked for.
    #[serde(default)]
    pub latest: bool,
    /// The repositories inside it too.
    #[serde(default)]
    pub modules: bool,
    /// Only while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<CloneStep>,
    /// Of this step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    /// What came over the network so far.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// So much of it that only the latest version is worth offering.
    #[serde(default)]
    pub large: bool,
    /// Only with `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<CloneWhy>,
    /// What a clone that failed left on the disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    /// Its session is still to start.
    #[serde(default)]
    pub waits: bool,
    /// The terminal its session started in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
    /// Why no session started, in the caller's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_started: Option<String>,
    /// A first message waits for a page that writes it.
    #[serde(default)]
    pub message: bool,
}

/// `Request::Clones` answer, the oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClonesData {
    /// All but those that were closed.
    pub clones: Vec<CloneData>,
}

/// What to do with a clone (`Request::CloneAct`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum CloneAct {
    /// End it and clear away what it made. One that is over starts no session.
    Stop {},
    /// It was read: it is listed no more, and its message is dropped.
    Seen {},
    /// Once more, as another clone: one that runs is stopped first.
    Again {
        /// The key of the new one.
        new_key: String,
        /// Only the latest version this time.
        #[serde(default)]
        latest: bool,
    },
    /// Its session is to start (once more).
    Start {},
    /// The caller starts the session now: hands `launch` out, to one asker only.
    Take {},
    /// What came of that start.
    Started {
        /// The new terminal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        term: Option<String>,
        /// Why there is none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// The first message. The page that takes it writes it; no other gets it then.
    Message {
        /// The page's own word for itself.
        page: String,
        /// It writes it now. Otherwise it only shows it.
        take: bool,
    },
}

/// `Request::CloneAct` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneActData {
    /// The clone as it is then; for `again` the new one.
    pub row: CloneData,
    /// Only for `take`, and only once: what `make_clone` was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<String>,
    /// Only for `message`: the text, while it is there for this page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Whether the host's `gh` can say which repositories are the person's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MyReposState {
    /// It said so.
    Ready,
    /// There is no `gh`.
    NoGh,
    /// It is not signed in.
    SignedOut,
    /// It gave no answer.
    Failed,
}

/// One repository of a [`MyReposData`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyRepo {
    /// `owner/name`.
    pub name: String,
    /// Others cannot see it.
    pub private: bool,
    /// Its size on the server, in KiB.
    pub kib: u32,
}

/// `Request::MyRepos` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyReposData {
    /// Whether the list is one.
    pub state: MyReposState,
    /// The last changed first.
    pub repos: Vec<MyRepo>,
}

/// Success payload for `search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchData {
    /// The sessions with at least one hit, by id.
    pub terms: Vec<SearchTerm>,
    /// How many sessions were searched to the end.
    pub searched: u32,
    /// How many were not: they did not answer, or the time was up.
    pub skipped: u32,
}

/// The hits of one session in a [`SearchData`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchTerm {
    /// Session id.
    pub id: String,
    /// At most five lines that hold the text, newest first.
    pub hits: Vec<SearchHit>,
    /// Whether older lines hold it too.
    pub more: bool,
}

/// One line that holds the searched text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    /// The line, cut to 240 characters around the match.
    pub text: String,
    /// How many lines above the last line with text it is (0: it is that
    /// line).
    pub from_end: u32,
}

/// Empty success payload (`{}` for keys / enter / release / resize).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmptyData {}

/// Success payload for `upload` (`{"path","bytes","mime","sha256"}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadData {
    /// Absolute path of the stored file (no spaces).
    pub path: String,
    /// Number of bytes stored.
    pub bytes: u64,
    /// The sniffed mime type.
    pub mime: String,
    /// Lowercase hex sha256 of the bytes (also the file stem).
    pub sha256: String,
}

/// Success payload for `upload_begin` (`{"upload","chunk_max"}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadBeginData {
    /// The runner-minted token (32 lowercase hex) naming the open upload.
    pub upload: String,
    /// Largest chunk one `upload_append` may carry.
    pub chunk_max: u64,
}

/// Success payload for `upload_append` (`{"received"}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadAppendData {
    /// Bytes received so far (the next chunk's offset).
    pub received: u64,
}

/// Success payload for `upload_commit`
/// (`{"path","bytes","mime","kind","sha256","name"}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileData {
    /// Absolute path of the stored file (no spaces).
    pub path: String,
    /// Number of bytes stored.
    pub bytes: u64,
    /// The sniffed mime for a picture, else the declared one (or
    /// `application/octet-stream`).
    pub mime: String,
    /// The sniffed kind: `image`, `pdf`, `text` or `opaque`.
    pub kind: String,
    /// Lowercase hex sha256 of the bytes.
    pub sha256: String,
    /// The stored file name (`<sha256[..12]>-<stem>.<ext>`).
    pub name: String,
}

/// Success payload for `upload_remove`: the file is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadRemoveData {
    /// The stored name that was removed.
    pub name: String,
    /// Its size.
    pub bytes: u64,
    /// The stored files still there that hold the same bytes under another
    /// name (their names start with the same hash), sorted.
    pub same: Vec<String>,
}

/// One listed entry of an `fs_ls` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsEntry {
    /// The entry's file name (valid UTF-8, no control characters).
    pub name: String,
    /// `file` or `dir`; nothing else is ever listed.
    pub kind: String,
    /// `st_size` for a file, 0 for a directory.
    pub bytes: u64,
    /// Modification time, unix seconds.
    pub mtime_unix: i64,
    /// Whether the name starts with a dot.
    pub hidden: bool,
}

/// Success payload for `fs_ls`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsLsData {
    /// The root that was listed (`cwd` or `up`).
    pub root: String,
    /// The listed directory, relative to the root (empty for the root).
    pub dir: String,
    /// At most 500 entries: directories first, then files, each bytewise by name.
    pub entries: Vec<FsEntry>,
    /// True iff more entries existed than were returned.
    pub truncated: bool,
    /// Entries left out because they are not a regular file or a
    /// directory (symlinks, fifos, sockets, devices) or their name cannot
    /// be represented (not UTF-8, control characters).
    pub skipped: u32,
}

/// How the last reading of the plans ended (`usage_limits`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UsageLimitsState {
    /// omp answered and its answer was read.
    Ok,
    /// Switched off in the runner's own options.
    Off,
    /// No omp program on this host.
    NotInstalled,
    /// omp did not finish in time.
    TimedOut,
    /// omp could not be started, or ended with an error.
    Failed,
    /// omp's answer is not one this runner can read (an omp of another
    /// version, or far too much text).
    Unreadable,
}

/// Whether a plan window still lets requests through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UsageWindowStatus {
    /// Requests go through.
    Ok,
    /// Used up until it resets.
    Exhausted,
}

/// One window of a plan (`usage_limits`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageWindowRow {
    /// Short name of the window (`5h`, `7d`), with the model family after a
    /// colon when it counts only that one (`7d:opus`).
    pub window: String,
    /// omp's words for it.
    pub label: String,
    /// Counts for the whole plan, not for one model family only.
    pub shared: bool,
    /// Whole percent used; 100 only when all of it is used.
    pub used_pct: Option<u8>,
    /// When it resets (unix seconds), if omp knows.
    pub resets_unix: Option<i64>,
    /// Whether it still lets requests through.
    pub status: UsageWindowStatus,
}

/// One signed-in account of a provider (`usage_limits`). It says nothing
/// about who the account belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsagePlanRow {
    /// omp's provider id (`anthropic`, `openai-codex`, ...).
    pub provider: String,
    /// omp's own mask of the account, only when the provider has several.
    pub account: Option<String>,
    /// When omp asked the provider (unix seconds).
    pub fetched_unix: Option<i64>,
    /// The windows, in omp's order. Never empty.
    pub limits: Vec<UsageWindowRow>,
}

/// Success payload for `usage_limits`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimitsData {
    /// How the last reading ended.
    pub state: UsageLimitsState,
    /// When that was (unix seconds); `null` when nothing was run.
    pub checked_unix: Option<i64>,
    /// The plans of the last reading that worked: after a failed one they
    /// are older than `checked_unix`.
    pub providers: Vec<UsagePlanRow>,
}

/// What can be done to a job in the queue of heavy jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnAct {
    /// Before all others that wait. Nothing for a job that runs.
    First,
    /// End it: TERM to the whole command, KILL after 10 seconds. A job that
    /// waits leaves the queue.
    Stop,
}

/// Whether a job runs or waits for its turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnState {
    /// It waits.
    Waiting,
    /// It runs.
    Running,
}

/// One job of the queue (`turns`). It never carries the command line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRow {
    /// The job's id.
    pub id: String,
    /// What it is: the name it was given, or the program and its first word.
    pub name: String,
    /// The last part of the folder it runs in.
    pub folder: String,
    /// The terminal it was started in, if it was one.
    pub term_id: Option<String>,
    /// Whether it runs.
    pub state: TurnState,
    /// Since when it is in that state (unix seconds).
    pub since_unix: i64,
    /// Somebody asked to end it, and it has not ended yet.
    pub stopping: bool,
}

/// Success payload for `turns` and `turn_act`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnsData {
    /// Those that run first, then those that wait, the next one first.
    pub turns: Vec<TurnRow>,
}

/// One terminal of a `term_sessions` reply (DISPREBIND).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermSessionEntry {
    /// Terminal id.
    pub id: String,
    /// The terminal's pane pid, if known.
    pub pane_pid: Option<u32>,
    /// Harness running in the terminal, if known.
    pub harness: Option<Harness>,
    /// The terminal's launch working directory (`@kb_cwd`), if known.
    pub cwd: Option<String>,
    /// The harness session id the runner ATTESTS for this terminal, or
    /// `null` when any attestation check fails (see
    /// `runner::term_sessions`).
    pub session_id: Option<String>,
}

/// Where a program runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HolderPlace {
    /// In one of this runner's terminals.
    Inside,
    /// Not in one of them.
    Outside,
    /// The runner cannot tell.
    Unknown,
}

/// A live program that holds a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHolder {
    /// `claude` or `omp`.
    pub harness: Harness,
    /// The session, as the program's own files name it.
    pub session_id: String,
    /// Its process id.
    pub pid: u32,
    /// When it started (unix seconds), if known.
    pub started_unix: Option<i64>,
    /// Where it runs.
    pub place: HolderPlace,
    /// How the program itself says it stands, right now. Absent for omp, for a
    /// Claude that writes no status, and from an older runner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stand: Option<HolderStand>,
}

/// How a program says it stands, in its own record. Closed words only: nothing
/// of what it asks or shows is in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HolderStand {
    /// What it does.
    pub status: HolderStatus,
    /// What it waits for; only with `waiting`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<HolderWait>,
    /// Since when (unix milliseconds).
    pub since_ms: i64,
}

/// What a program does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HolderStatus {
    /// A turn runs.
    Busy,
    /// Its turn is over, or none began.
    Idle,
    /// No dialog is open and a shell command of it runs. Claude 2.1.358 writes
    /// it and documents it nowhere, so whose turn it is stays open.
    Shell,
    /// A dialog is open.
    Waiting,
    /// A word this runner does not know.
    Other,
}

/// What the open dialog of a program is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HolderWait {
    /// An approval, its own or of a helper or the sandbox.
    Permission,
    /// A question to the person.
    Question,
    /// A dialog the person opened: nobody asks anything.
    Dialog,
    /// A word this runner does not know, or none.
    Other,
}

/// A live program of which the runner cannot tell which session it holds, or
/// whether a person is at it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnclearProgram {
    /// `claude` or `omp`.
    pub harness: Harness,
    /// Its process id.
    pub pid: u32,
    /// Where it runs.
    pub place: HolderPlace,
    /// The sessions it may hold. EMPTY means any session of this harness.
    pub may_hold: Vec<String>,
}

/// Success payload for `session_holders`. For one session of a harness: a row
/// in `holders` says who holds it (two rows are two programs); without one, a
/// row in `unclear` that names it or names none, or the harness in `unread`,
/// means NOT KNOWN; only without all three does nobody hold it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHoldersData {
    /// By pid.
    pub holders: Vec<SessionHolder>,
    /// By pid.
    pub unclear: Vec<UnclearProgram>,
    /// The harnesses of which nothing could be looked at.
    pub unread: Vec<Harness>,
}

/// Success payload for `outside_check`: the program could be ended now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideCheckData {
    /// What was seen, opaque: `outside_end` refuses when it is not the same any
    /// more. It holds no pid, folder or time in readable form.
    pub seen: String,
}

/// Success payload for `outside_end`: the program was asked to end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideEndData {
    /// It has ended. `false`: it still runs, and it will not be asked again.
    pub gone: bool,
    /// The folder of the session, to go on in. Never for a page or a log.
    pub cwd: String,
}

/// One file of an `fs_recent` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsRecentEntry {
    /// Path relative to the launch working directory, `/`-joined.
    pub path: String,
    /// The file's own name (final path component).
    pub name: String,
    /// `st_size`.
    pub bytes: u64,
    /// Modification time, unix seconds.
    pub mtime_unix: i64,
}

/// Success payload for `fs_recent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsRecentData {
    /// The session start time the walk compared against, unix seconds.
    pub since_unix: i64,
    /// At most 500 files, newest first (ties by path, bytewise).
    pub entries: Vec<FsRecentEntry>,
    /// True iff more files matched than were returned, or the scan cap hit.
    pub truncated: bool,
    /// Entries left out by the hard denies (dotenv, key material, git
    /// objects) or because their name cannot be represented.
    pub skipped: u32,
}

/// Success payload for `fs_tail` (TAILCORE). The lines are the transcript's
/// own bytes, unscrubbed and untranslated (an omp session's are omp's own
/// JSONL): the runner never inspects or logs them, and the relay scrubs
/// them before anything leaves the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsTailData {
    /// The file's inode at read time.
    pub inode: u64,
    /// The file's size at read time.
    pub size: u64,
    /// Source offset of the first byte of `lines`.
    pub start_offset: u64,
    /// Offset the next delta read resumes from.
    pub next_offset: u64,
    /// The request's `from`/`inode` no longer matched (the file shrank or
    /// was replaced) so `lines` is a fresh backward window.
    pub truncated_restart: bool,
    /// An unterminated line over the fragment guard was dropped.
    #[serde(default)]
    pub fragment_dropped: bool,
    /// Complete, newline-terminated JSONL lines (possibly empty).
    pub lines: String,
}

/// One file beside a transcript, for `fs_tail` (AGENTS). It is made of names
/// and never of a path: the runner checks each name and builds the path. A name
/// that is not a plain token (for an omp agent: no separator, no leading dot,
/// at most 128 bytes) is `bad-request`; a file that is not there is
/// `not-found`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum FsSide {
    /// The transcript of one agent, read exactly as the main one is.
    Agent {
        /// The workflow run it belongs to (Claude); absent for an agent that
        /// the session started itself, and always for omp.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
        /// The omp agent whose folder holds the file; absent at the top level,
        /// and always for Claude.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        /// The agent's id, as `fs_agents` lists it.
        id: String,
    },
    /// The journal of one workflow run, read as a transcript is.
    Journal {
        /// The run.
        run: String,
    },
    /// The file that is written when a workflow run ends. It is ONE JSON
    /// document and not lines, so `lines` is the whole file, `start_offset` is
    /// 0, and `from`, `inode` and `max_bytes` are ignored. Over 1 MiB it is
    /// refused as `too-large`.
    Run {
        /// The run.
        run: String,
    },
}

/// What a file of [`FsAgentsData`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FsAgentFileKind {
    /// An agent's transcript. Claude: `<sid>/subagents/agent-<id>.jsonl` and
    /// `<sid>/subagents/workflows/<run>/agent-<id>.jsonl`. omp:
    /// `<ts>_<sid>/<id>.jsonl` and `<ts>_<sid>/<parent>/<id>.jsonl`. omp keeps
    /// other `.jsonl` files there too (`changes.jsonl`): the reader tells them
    /// apart by their first record.
    Agent,
    /// `<sid>/subagents/workflows/<run>/journal.jsonl`.
    Journal,
    /// `<sid>/workflows/<run>.json`, there only once the run has ended.
    Run,
    /// `<sid>/workflows/scripts/<name>-<run>.js`: listed for its name, which
    /// is all that names a run still going on. It cannot be read.
    Script,
}

/// One file of [`FsAgentsData`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsAgentFile {
    /// What it is.
    pub kind: FsAgentFileKind,
    /// The workflow run it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// The omp agent whose folder holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// `agent`: the agent's id. `script`: the workflow's name. Absent for the
    /// other two, which `run` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Size in bytes.
    pub size: u64,
    /// Modification time, unix milliseconds.
    pub mtime_ms: i64,
    /// The file's inode: with `size` it tells whether a read is still current.
    pub inode: u64,
    /// The raw text of Claude's `agent-<id>.meta.json`; absent when there is
    /// none or it is over 8 KiB. Not parsed and not scrubbed here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<String>,
    /// omp: `<id>.md`, the agent's result, is there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_output: bool,
}

/// Success payload of `fs_agents` (AGENTS): the newest files first, from at
/// most 64 runs and at most 400 files in all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsAgentsData {
    /// The files.
    pub files: Vec<FsAgentFile>,
    /// How many files the two caps left out.
    pub more: u32,
}

/// Header payload of a successful `fs_get` reply. The envelope line
/// carrying it is followed by exactly `len` raw bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsGetData {
    /// The file's total size in bytes at open time.
    pub size: u64,
    /// Number of raw bytes that follow the header line.
    pub len: u64,
    /// Modification time, unix seconds.
    pub mtime_unix: i64,
    /// The file's own name (final path component).
    pub name: String,
}

/// What the working tree is compared with (`fs_diff`, `fs_changes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FsBase {
    /// The last commit: what is not committed yet.
    Head,
    /// The commit where this branch left the default branch: everything done
    /// on it, committed or not.
    Branch,
}

/// Outcome of an `fs_diff` (CHGDIFF). Every expected state is a typed
/// value of an `ok` reply, so the relay never turns one into a 5xx.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FsDiffState {
    /// The file differs from HEAD; `diff` carries the unified diff.
    Diff,
    /// No difference from HEAD.
    Clean,
    /// Not tracked by git (no diff to show).
    Untracked,
    /// Git reports a binary difference.
    Binary,
    /// The diff exceeded the byte cap: no body, `bytes` is what was seen.
    TooLarge,
    /// The launch cwd is not inside a usable git work tree.
    NotARepo,
    /// No `git` executable on the runner's PATH.
    NoGit,
    /// The path names nothing (not tracked, not on disk).
    PathNotFound,
    /// The repository has no default branch this one started from (only for
    /// the base `branch`).
    NoBase,
}

/// Success payload for `fs_diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsDiffData {
    /// The outcome.
    pub state: FsDiffState,
    /// The unified diff text; present only for `diff`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    /// Size of the diff text (`diff`), or the bytes seen before the cap
    /// stopped git (`too-large`); 0 otherwise.
    pub bytes: u64,
    /// True iff the cap was hit (`too-large`).
    pub truncated: bool,
}

/// Outcome of an `fs_changes`. Every expected state is a typed value of an
/// `ok` reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FsChangesState {
    /// `files` is the list; an empty one means that nothing changed.
    Listed,
    /// The launch cwd is not inside a usable git work tree.
    NotARepo,
    /// No `git` executable on the runner's PATH.
    NoGit,
    /// Base `branch`: no default branch, or nothing in common with it.
    NoBase,
    /// Base `branch`: HEAD is a commit of the default branch, so the branch
    /// has none of its own.
    OnBase,
}

/// How a file of an `fs_changes` reply changed. A renamed file is one
/// deleted and one added file, because a diff describes exactly one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FsChangeStatus {
    /// New, and known to git.
    Added,
    /// Changed (its text, its mode or its type).
    Modified,
    /// Gone.
    Deleted,
    /// New, and not known to git yet.
    Untracked,
}

/// One entry of an `fs_changes` reply: a file, or a new folder with more
/// files than are worth a line each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsChangedFile {
    /// Relative to the launch cwd; a folder ends with `/`.
    pub path: String,
    /// How it changed.
    pub status: FsChangeStatus,
    /// Added lines; `null` when they were not counted (a binary, a large new
    /// file, a folder).
    pub added: Option<u32>,
    /// Removed lines; `null` like `added`.
    pub removed: Option<u32>,
    /// Git (or a NUL byte in a new file) says that it is no text.
    pub binary: bool,
    /// Only for a folder: how many new files are in it. 0 is a folder that is
    /// a git repository of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// Another value after the file was written again; opaque.
    pub stamp: String,
}

/// Success payload for `fs_changes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsChangesData {
    /// The outcome.
    pub state: FsChangesState,
    /// What was compared with: a short commit id, or the name of the default
    /// branch. `null` when there is none.
    pub base_label: Option<String>,
    /// In path order.
    pub files: Vec<FsChangedFile>,
    /// How many more entries there are than `files` holds.
    pub more: u32,
    /// Changed files that are counted and not named: the ones on the hard
    /// deny list, and those whose name is no plain text.
    pub unnamed: u32,
    /// Git's own list was longer than is read: there are more changes than
    /// `files` and `more` say.
    pub truncated: bool,
    /// The folder that was read. Absent when it is in no repository, or when
    /// git did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<FsChangesPlace>,
}

/// The folder an `fs_changes` reply is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsChangesPlace {
    /// The top folder of the copy, or of the main folder.
    pub folder: String,
    /// Its name.
    pub name: String,
    /// It is the main folder.
    pub main: bool,
    /// The branch; `null` when it is on none.
    pub branch: Option<String>,
    /// Commits of this branch that no default branch has; for the default branch
    /// itself those the remote's does not have. `null` when that is not known, and
    /// for a default branch without a remote.
    pub commits: Option<u32>,
    /// The branch is the default one.
    pub default_branch: bool,
    /// The default branch to compare this one with, as git names it: `main`, or
    /// `origin/main` where the local one is behind. Only with commits of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare_with: Option<String>,
    /// Only for the session's own folder, and only when that is a copy in the
    /// place where kb makes them: where its work can go.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_copy: Option<FsOwnCopy>,
}

/// Where the work of a copy that kb made can go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsOwnCopy {
    /// The branch the main folder is on now; absent when it is on none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_branch: Option<String>,
    /// The project has a remote.
    pub remote: bool,
}

/// One copy of an `fs_copies` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsCopy {
    /// Names it in `fs_changes` and `fs_diff`; opaque.
    pub id: String,
    /// The name of its folder.
    pub name: String,
    /// The folder, absolute.
    pub folder: String,
    /// It is the main folder.
    pub main: bool,
    /// The session's launch cwd is in it.
    pub own: bool,
    /// The branch; `null` when it is on none.
    pub branch: Option<String>,
    /// When its last commit was made, unix seconds; `null` when not known.
    pub committed_at: Option<i64>,
}

/// Success payload for `fs_copies`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsCopiesData {
    /// `listed`, `not-a-repo` or `no-git`.
    pub state: FsChangesState,
    /// The session's own first, then the main folder, then by last commit, the
    /// newest first.
    pub copies: Vec<FsCopy>,
    /// How many more there are.
    pub more: u32,
    /// Where in its copy the launch cwd is (`web/app`); absent at its top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub: Option<String>,
}

/// The shell an `exec` runs its command line with (a closed set; the
/// runner looks the name up on its own PATH).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExecShell {
    /// POSIX `sh`.
    Sh,
    /// `bash`.
    Bash,
    /// `zsh`.
    Zsh,
}

impl ExecShell {
    /// The wire string, which is also the program name looked up on PATH.
    pub fn as_str(self) -> &'static str {
        match self {
            ExecShell::Sh => "sh",
            ExecShell::Bash => "bash",
            ExecShell::Zsh => "zsh",
        }
    }
}

/// Outcome of an `exec` (EXEC). Every expected outcome is a typed value of
/// an `ok` reply, so the relay never turns one into a 5xx.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecState {
    /// The command ended by itself; `exit_code` carries its status.
    Exited,
    /// The command was ended by a signal it did not get from the runner;
    /// `signal` carries the number.
    Signaled,
    /// The deadline passed and the runner ended the command; `signal` is
    /// the signal that was needed.
    TimedOut,
    /// The requested shell is not on the runner's PATH; nothing ran.
    ShellNotFound,
    /// The runner is already running its limit of commands; nothing ran.
    Busy,
}

/// Success payload for `exec`. Every field is always present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecData {
    /// The outcome.
    pub state: ExecState,
    /// The exit status; present only for `exited`.
    pub exit_code: Option<i32>,
    /// The signal number; present only for `signaled` and `timed-out`.
    pub signal: Option<i32>,
    /// Standard output and standard error, interleaved as written, decoded
    /// lossily as UTF-8 and cut at the output cap.
    pub output: String,
    /// True iff the command wrote more than the output cap (the rest was
    /// discarded).
    pub truncated: bool,
    /// Wall time from spawn to reap, in milliseconds (0 when nothing ran).
    pub duration_ms: u64,
}

/// Header payload of a successful `media` reply (`{"len": N}`). The
/// envelope line carrying it is followed on the same connection by
/// exactly `len` raw picture bytes (never base64).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaData {
    /// Number of raw bytes that follow the header line.
    pub len: u64,
}

/// Where a folder stands in git. `main: null` is an answer too: it is in no
/// repository. The answer of [`Request::Place`], and the `place` of a
/// [`SessionInfo`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceData {
    /// The main folder of the repository, whichever copy the folder is in.
    pub main: Option<String>,
    /// The top folder of the copy or the main folder it is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// The name of the copy: the folder of a linked `git worktree`. Absent in
    /// the main folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
    /// The branch; absent when it is on none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// Session facts returned by `Request::List` inside `Response::Ok` `data`.
///
/// Every fact is `Option` and serializes `None` as an explicit `null`:
/// a stale socket (which answers nothing) appears with all facts null
/// and `stale: true`, so ONE type covers live and stale sessions (the
/// kb-server mirror spells the same shape).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// Session id.
    pub id: String,
    /// Harness running in the session.
    #[serde(default)]
    pub harness: Option<Harness>,
    /// Working directory.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Start time as unix seconds.
    #[serde(default)]
    pub started_unix: Option<i64>,
    /// Resume session id, if any.
    pub resume_sid: Option<String>,
    /// Pane pid.
    #[serde(default)]
    pub pane_pid: Option<u32>,
    /// Grid columns.
    #[serde(default)]
    pub cols: Option<u16>,
    /// Grid rows.
    #[serde(default)]
    pub rows: Option<u16>,
    /// Whether bracketed paste is enabled in the pane.
    pub bracket_paste_flag: bool,
    /// Whether the pane is dead.
    pub pane_dead: bool,
    /// Exit code, if any.
    pub exit_code: Option<i32>,
    /// Grid owner, if any.
    pub grid_owner: Option<String>,
    /// `kb-term.conf` version the holder loaded.
    #[serde(default)]
    pub conf_version: u32,
    /// The anchor client pid, if any.
    #[serde(default)]
    pub anchor_pid: Option<u32>,
    /// Whether the holder socket did not answer (stale).
    #[serde(default)]
    pub stale: bool,
    /// The terminal's renderer (`@kb_renderer`); present only for a
    /// `fullscreen` terminal, absent means classic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<Renderer>,
    /// The terminal's look (`@kb_look`); absent for one that was started
    /// without a look and never got one, which is dark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<Look>,
    /// kb started the program on a theme that follows the look
    /// (`@kb_look_follows`). Absent means its colours are its own setting.
    #[serde(default, skip_serializing_if = "is_false")]
    pub look_follows: bool,
    /// The holder did not answer inside the probe window (BPH-S1): it may
    /// well be alive, so it is never offered Remove or Resume. `stale`
    /// stays true for it, exactly as before; absent means it answered or
    /// is gone.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unresponsive: bool,
    /// Present for a terminal with no holder (BPH-S1): why it ended, from
    /// its exit record, or `reason: unknown` when nothing was recorded.
    /// Such a row also carries `stale: true`, so an older daemon still
    /// treats it as a leftover it can reap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<EndedInfo>,
    /// Present for a live holder whose cgroup could be read (BPH-S1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryFacts>,
    /// Where `cwd` stands in git; absent while nobody could say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceData>,
    /// Who has its browser (BROWSER); absent when none runs or ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<BrowserState>,
    /// Label, pin and title: three more fields of the row, all there or all
    /// absent.
    #[serde(flatten)]
    pub meta: Option<TermMeta>,
}

/// What a session is called and whether it is pinned. The three fields are
/// absent from a row when they are not known (a stale socket, an older
/// runner); `null` and `false` mean known and not set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermMeta {
    /// The operator's label (`@kb_label`, at most 40 characters).
    pub label: Option<String>,
    /// Whether the operator pinned it (`@kb_pinned`).
    pub pinned: bool,
    /// The title the program set on its own terminal, cleaned and at most
    /// 120 characters; `null` when it set none.
    pub title: Option<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Why a terminal ended (BPH-S1). The ONLY word a client branches on:
/// `paused_*` is written only by the runner's own pause op, `oom_kill`
/// only from a systemd fact (the unit's result), never inferred. A value
/// from a newer runner reads as `unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// The session ended on its own.
    Exited,
    /// Paused by the memory policy.
    PausedMemory,
    /// Paused by the operator.
    PausedManual,
    /// The kernel or systemd-oomd killed the holder.
    OomKill,
    /// The holder died of a signal.
    Signal,
    /// The holder unit failed (exit code, timeout, resources).
    Failed,
    /// Nothing was recorded, or a value this build does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

impl EndReason {
    /// The snake_case wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            EndReason::Exited => "exited",
            EndReason::PausedMemory => "paused_memory",
            EndReason::PausedManual => "paused_manual",
            EndReason::OomKill => "oom_kill",
            EndReason::Signal => "signal",
            EndReason::Failed => "failed",
            EndReason::Unknown => "unknown",
        }
    }

    /// Whether this is one of the two pause reasons.
    pub fn is_pause(self) -> bool {
        matches!(self, EndReason::PausedMemory | EndReason::PausedManual)
    }
}

/// Who ended a terminal (BPH-S1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndedBy {
    /// The daemon's memory policy.
    Policy,
    /// The operator.
    Operator,
    /// The host (the kernel, systemd, systemd-oomd).
    Host,
    /// The session exited itself.
    SelfExit,
    /// Not known, or a value this build does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// How far an exit record got (BPH-S1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitState {
    /// A pause is under way: the record is durable, the holder may still
    /// be stopping.
    Pausing,
    /// Final.
    Done,
    /// A value this build does not know (read as final).
    #[default]
    #[serde(other)]
    Unknown,
}

/// Memory facts at the moment a terminal ended (BPH-S1). Every field is
/// best effort and absent when it could not be read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndMemory {
    /// The highest the unit's memory reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_bytes: Option<u64>,
    /// Memory in use when it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_bytes: Option<u64>,
    /// Anonymous memory when it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anon_bytes: Option<u64>,
    /// Swapped-out memory when it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_bytes: Option<u64>,
}

/// Why and how a terminal ended (BPH-S1): the wire form of the exit
/// record (`kb-term-exit/1`) without its schema string. Additive only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedInfo {
    /// How far the record got.
    #[serde(default)]
    pub state: ExitState,
    /// Why it ended.
    #[serde(default)]
    pub reason: EndReason,
    /// Who ended it.
    #[serde(default)]
    pub by: EndedBy,
    /// When (unix seconds); absent when nothing was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_unix: Option<i64>,
    /// The exit status of the holder process, when it exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<i32>,
    /// The signal that killed the holder (name or number as systemd
    /// reports it), when it was killed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
    /// Whether the graceful exit failed and the stop was forced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced: Option<bool>,
    /// The systemd service result (`oom-kill`, `signal`, `exit-code`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// Memory facts at that moment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<EndMemory>,
    /// For a pause: an estimate of the memory it freed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freed_bytes_est: Option<u64>,
    /// For a pause: how long the session had been idle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_secs: Option<u64>,
    /// For a pause: whether the working directory had uncommitted changes
    /// (best effort, never blocks the pause).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirty_cwd: Option<bool>,
    /// For a pause: the harness session id to resume with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_sid: Option<String>,
}

impl EndedInfo {
    /// A record with only its three required facts.
    pub fn new(state: ExitState, reason: EndReason, by: EndedBy) -> Self {
        EndedInfo {
            state,
            reason,
            by,
            at_unix: None,
            exit_status: None,
            signal: None,
            forced: None,
            result: None,
            memory: None,
            freed_bytes_est: None,
            idle_secs: None,
            dirty_cwd: None,
            resume_sid: None,
        }
    }
}

/// A live terminal's memory, read from its cgroup (BPH-S1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFacts {
    /// `memory.current`.
    pub current_bytes: u64,
    /// `anon` from `memory.stat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anon_bytes: Option<u64>,
    /// `file` from `memory.stat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_bytes: Option<u64>,
    /// `shmem` from `memory.stat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shmem_bytes: Option<u64>,
    /// `memory.swap.current`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_bytes: Option<u64>,
    /// `memory.peak`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_bytes: Option<u64>,
    /// `memory.high`: above it the kernel slows the terminal down and takes
    /// memory back from it. Absent without a limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_bytes: Option<u64>,
    /// `memory.max`: at it the kernel stops a program of the terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// `oom_kill` from `memory.events`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oom_kills: Option<u64>,
    /// `pids.current`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pids: Option<u64>,
}

/// One PSI line pair (`some` and `full`) of a `memory.pressure` file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Psi {
    /// `some avg10`.
    pub some_avg10: f64,
    /// `some avg60`.
    pub some_avg60: f64,
    /// `full avg10`.
    pub full_avg10: f64,
    /// `full avg60`.
    pub full_avg60: f64,
}

/// Host memory as the `memory` op reports it (BPH-S1), and the pressure of its
/// processor and disks. An older runner sends no `cpu` and no `io`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostMemory {
    /// `/sys/fs/cgroup/user.slice/memory.pressure`: the metric systemd-oomd
    /// acts on. Absent when unreadable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_slice: Option<Psi>,
    /// `/proc/pressure/memory` (display only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<Psi>,
    /// `MemTotal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_total_bytes: Option<u64>,
    /// `MemAvailable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_available_bytes: Option<u64>,
    /// `SwapTotal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_total_bytes: Option<u64>,
    /// `SwapFree`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_free_bytes: Option<u64>,
    /// Swap in use, in percent (absent without swap).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_used_pct: Option<f64>,
    /// `/proc/pressure/cpu`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<Psi>,
    /// `/proc/pressure/io`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub io: Option<Psi>,
    /// The runner's verdict: programs wait for the processor. It has a memory,
    /// so that a figure at the limit does not flip it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cpu_busy: bool,
    /// The same of the disks.
    #[serde(default, skip_serializing_if = "is_false")]
    pub io_busy: bool,
}

/// What an [`OtherLoad`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadKind {
    /// A container; the name is the command of its first process.
    Container,
    /// A service of the system; the name is that of its unit.
    Service,
    /// Everything else that runs as this user, as one entry without a name.
    Own,
    /// A kind a newer runner knows.
    #[serde(other)]
    Unknown,
}

/// What a program that is not a terminal uses of the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OtherLoad {
    /// What it is.
    pub kind: LoadKind,
    /// Its name; empty when there is none.
    pub name: String,
    /// Cores in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_cores: Option<f64>,
    /// Bytes read from the disks per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_bps: Option<u64>,
    /// Bytes written to the disks per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_bps: Option<u64>,
}

/// The facts of one terminal's cgroup (BPH-S1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TermCgroup {
    /// Memory.
    pub memory: MemoryFacts,
    /// `memory.pressure` `some avg10` of the unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure_some_avg10: Option<f64>,
    /// `memory.pressure` `full avg10` of the unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure_full_avg10: Option<f64>,
    /// `usage_usec` from `cpu.stat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_usage_usec: Option<u64>,
}

/// The tmux-derived facts of one terminal (BPH-S1), read only on request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermTmuxFacts {
    /// Unix time of the last input a client sent (tmux session activity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_input_unix: Option<i64>,
    /// The pane's foreground command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_command: Option<String>,
    /// How many panes the window has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panes: Option<u32>,
    /// Whether the tool's input box is empty; absent when the screen is not one
    /// that is known, which is not "empty".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composer_empty: Option<bool>,
}

/// One terminal in a `memory` reply (BPH-S1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TermMemory {
    /// Session id.
    pub id: String,
    /// The harness, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<Harness>,
    /// Whether the harness table allows the automatic pause.
    pub pause_auto: bool,
    /// Unix start time, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_unix: Option<i64>,
    /// The cgroup facts, or null when they could not be read (no
    /// permission, no systemd unit, a vanished holder).
    pub facts: Option<TermCgroup>,
    /// Registered viewers plus reserved stream slots.
    pub viewers: u32,
    /// A pause is under way.
    pub pausing: bool,
    /// The tmux-derived facts, when asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmux: Option<TermTmuxFacts>,
    /// Cores in use since the reading before. Like the two rates below absent
    /// in the first answer after a start: a rate needs two readings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_cores: Option<f64>,
    /// Bytes read from the disks per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_bps: Option<u64>,
    /// Bytes written to the disks per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_bps: Option<u64>,
    /// `io.pressure` `full avg10` of the unit: how much of the last 10 s all
    /// of it stood waiting for a disk, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub io_full_avg10: Option<f64>,
}

/// The `memory` op's reply (BPH-S1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryReport {
    /// Sample time (unix seconds).
    pub at_unix: i64,
    /// Host memory and pressure.
    pub host: HostMemory,
    /// Live terminals.
    pub terms: Vec<TermMemory>,
    /// What else loads the host, the heaviest first (at most 8).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<OtherLoad>,
}

/// The guards a `pause` re-verifies (BPH-S1). Every guard defaults to ON
/// with its strictest value; a caller that does not send them gets all of
/// them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseGuards {
    /// Abort when any viewer or stream is attached.
    #[serde(default = "guard_on")]
    pub check_viewers: bool,
    /// Abort when a client sent input within `input_quiet_secs`.
    #[serde(default = "guard_on")]
    pub check_input: bool,
    /// Seconds of input quiet required (default 300).
    #[serde(default = "default_input_quiet")]
    pub input_quiet_secs: u64,
    /// Abort when the unit used more than `cpu_max_permille` of one core
    /// over the sample gap.
    #[serde(default = "guard_on")]
    pub check_cpu: bool,
    /// The CPU ceiling in thousandths of one core (default 20 = 2%).
    #[serde(default = "default_cpu_permille")]
    pub cpu_max_permille: u32,
    /// Seconds between the two samples (default 5, clamped 1..=30).
    #[serde(default = "default_sample_gap")]
    pub sample_gap_secs: u64,
    /// Abort unless the pane's foreground command is the harness.
    #[serde(default = "guard_on")]
    pub check_foreground: bool,
    /// Abort unless the input line is empty (and unreadable is a veto).
    #[serde(default = "guard_on")]
    pub check_composer: bool,
}

fn guard_on() -> bool {
    true
}
fn default_input_quiet() -> u64 {
    300
}
fn default_cpu_permille() -> u32 {
    20
}
fn default_sample_gap() -> u64 {
    5
}

impl Default for PauseGuards {
    fn default() -> Self {
        PauseGuards {
            check_viewers: true,
            check_input: true,
            input_quiet_secs: default_input_quiet(),
            check_cpu: true,
            cpu_max_permille: default_cpu_permille(),
            sample_gap_secs: default_sample_gap(),
            check_foreground: true,
            check_composer: true,
        }
    }
}

/// The `ended` op's reply row (BPH-S1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedRow {
    /// Session id.
    pub id: String,
    /// The harness, from the launch record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<Harness>,
    /// The working directory, from the launch record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Unix start time, from the launch record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_unix: Option<i64>,
    /// The harness session id the launch resumed, from the launch record.
    /// Always on the wire (`null` when none), as runner-pause-v1.json pins.
    #[serde(default)]
    pub resume_sid: Option<String>,
    /// The renderer, from the launch record (`fullscreen` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<Renderer>,
    /// Why it ended.
    pub ended: EndedInfo,
}

#[cfg(test)]
mod handoff_wire_tests {
    use super::*;

    const BASE: &str =
        r#"{"op":"launch","harness":"claude","argv":null,"resume_sid":null,"cwd":"/w"}"#;

    /// A launch without `handoff_from` still parses (old callers), a launch
    /// with it parses into `Some`, and `None` is omitted on serialise.
    #[test]
    fn launch_handoff_from_is_optional_and_omitted_when_none() {
        let old: Request = serde_json::from_str(BASE).unwrap();
        match &old {
            Request::Launch { handoff_from, .. } => assert_eq!(*handoff_from, None),
            other => panic!("expected launch, got {other:?}"),
        }
        let json = serde_json::to_string(&old).unwrap();
        assert!(
            !json.contains("handoff_from"),
            "None must be omitted: {json}"
        );

        let with: Request = serde_json::from_str(
            r#"{"op":"launch","harness":"omp","argv":null,"resume_sid":null,"cwd":"/w","handoff_from":"abc-123"}"#,
        )
        .unwrap();
        match &with {
            Request::Launch { handoff_from, .. } => {
                assert_eq!(handoff_from.as_deref(), Some("abc-123"));
            }
            other => panic!("expected launch, got {other:?}"),
        }
        let json = serde_json::to_string(&with).unwrap();
        assert!(json.contains(r#""handoff_from":"abc-123""#), "{json}");
        let back: Request = serde_json::from_str(&json).unwrap();
        assert_eq!(back, with);
    }

    #[test]
    fn launch_rules_are_optional_and_omitted_when_none() {
        let old: Request = serde_json::from_str(BASE).unwrap();
        assert!(matches!(&old, Request::Launch { rules: None, .. }));
        assert!(!serde_json::to_string(&old).unwrap().contains("rules"));
        let body = BASE.replace(r#""cwd":"/w""#, r#""cwd":"/w","rules":"Answer in Italian""#);
        let with: Request = serde_json::from_str(&body).unwrap();
        let json = serde_json::to_string(&with).unwrap();
        assert!(json.contains(r#""rules":"Answer in Italian""#), "{json}");
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), with);
    }

    #[test]
    fn launch_model_is_optional_and_one_plain_word() {
        let old: Request = serde_json::from_str(BASE).unwrap();
        assert!(!serde_json::to_string(&old).unwrap().contains("model"));
        let body = BASE.replace(r#""cwd":"/w""#, r#""cwd":"/w","model":"opus""#);
        let with: Request = serde_json::from_str(&body).unwrap();
        assert!(serde_json::to_string(&with)
            .unwrap()
            .contains(r#""model":"opus""#));
        for good in [
            "opus",
            "claude-opus-5-6",
            "openai-codex/gpt-6-luna:high",
            "sonnet[1m]",
        ] {
            assert!(is_model_name(good), "{good}");
        }
        for bad in [
            "",
            "-c",
            "--kb-off",
            "two words",
            "a\nb",
            "a;b",
            "$(x)",
            "è",
        ] {
            assert!(!is_model_name(bad), "{bad}");
        }
        assert!(!is_model_name(&"x".repeat(121)));
    }

    /// `deny_unknown_fields` still rejects a misspelled sibling.
    #[test]
    fn launch_still_rejects_unknown_fields() {
        let bad = r#"{"op":"launch","harness":"claude","argv":null,"resume_sid":null,"cwd":"/w","handoff":"x"}"#;
        assert!(serde_json::from_str::<Request>(bad).is_err());
    }

    /// FSR2: an old caller's launch (no `renderer`) parses to `None` and
    /// serialises without the key; `fullscreen` round-trips as the exact
    /// golden text; the set is closed (`classic` parses, anything else is
    /// refused at parse time).
    #[test]
    fn launch_renderer_is_optional_omitted_when_none_and_closed() {
        let old: Request = serde_json::from_str(BASE).unwrap();
        match &old {
            Request::Launch { renderer, .. } => assert_eq!(*renderer, None),
            other => panic!("expected launch, got {other:?}"),
        }
        let json = serde_json::to_string(&old).unwrap();
        assert!(!json.contains("renderer"), "None must be omitted: {json}");

        let golden = r#"{"op":"launch","harness":"claude","argv":null,"resume_sid":null,"cwd":"/w","cols":null,"rows":null,"env":null,"exit_keys":null,"renderer":"fullscreen"}"#;
        let with: Request = serde_json::from_str(golden).unwrap();
        match &with {
            Request::Launch { renderer, .. } => assert_eq!(*renderer, Some(Renderer::Fullscreen)),
            other => panic!("expected launch, got {other:?}"),
        }
        assert_eq!(serde_json::to_string(&with).unwrap(), golden);

        let classic = BASE.replace(r#""cwd":"/w""#, r#""cwd":"/w","renderer":"classic""#);
        let parsed: Request = serde_json::from_str(&classic).unwrap();
        match &parsed {
            Request::Launch { renderer, .. } => assert_eq!(*renderer, Some(Renderer::Classic)),
            other => panic!("expected launch, got {other:?}"),
        }
        for bad in ["\"full\"", "\"Fullscreen\"", "\"\"", "true", "1"] {
            let body = BASE.replace(r#""cwd":"/w""#, &format!(r#""cwd":"/w","renderer":{bad}"#));
            assert!(
                serde_json::from_str::<Request>(&body).is_err(),
                "renderer {bad} must be refused"
            );
        }
    }

    /// FSR2: `SessionInfo.renderer` is absent for classic (old JSON still
    /// parses; the key is never serialised as null) and present for
    /// fullscreen.
    #[test]
    fn session_info_renderer_is_skipped_when_absent() {
        let old = r#"{"id":"abc","harness":"claude","cwd":"/w","started_unix":1,"resume_sid":null,"pane_pid":2,"cols":120,"rows":40,"bracket_paste_flag":false,"pane_dead":false,"exit_code":null,"grid_owner":null,"conf_version":1,"anchor_pid":null,"stale":false}"#;
        let info: SessionInfo = serde_json::from_str(old).unwrap();
        assert_eq!(info.renderer, None);
        assert!(!serde_json::to_string(&info).unwrap().contains("renderer"));
        let mut full = info.clone();
        full.renderer = Some(Renderer::Fullscreen);
        let json = serde_json::to_string(&full).unwrap();
        assert!(json.contains(r#""renderer":"fullscreen""#), "{json}");
        assert_eq!(serde_json::from_str::<SessionInfo>(&json).unwrap(), full);
    }

    /// The label, pin and title of a row are known together or absent
    /// together: a row from an older runner has none of the three keys, and
    /// a row that knows them carries an unset one as `null` or `false`.
    #[test]
    fn session_info_meta_is_absent_when_unknown_and_explicit_when_unset() {
        let old = r#"{"id":"abc","harness":"claude","cwd":"/w","started_unix":1,"resume_sid":null,"pane_pid":2,"cols":120,"rows":40,"bracket_paste_flag":false,"pane_dead":false,"exit_code":null,"grid_owner":null,"conf_version":1,"anchor_pid":null,"stale":false}"#;
        let mut info: SessionInfo = serde_json::from_str(old).unwrap();
        assert_eq!(info.meta, None);
        assert_eq!(serde_json::to_string(&info).unwrap(), old);

        info.meta = Some(TermMeta::default());
        let json = serde_json::to_string(&info).unwrap();
        assert!(
            json.ends_with(r#","label":null,"pinned":false,"title":null}"#),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<SessionInfo>(&json).unwrap(), info);
    }
}

#[cfg(test)]
mod exec_wire_tests {
    use super::*;

    /// The request's exact JSON: `timeout_secs` is omitted when `None`
    /// and present otherwise, and both shapes parse back to the same value.
    #[test]
    fn exec_request_json_is_pinned_and_omits_an_absent_timeout() {
        let bare = Request::Exec {
            id: "abcd1234".to_string(),
            command: "ls -la".to_string(),
            shell: ExecShell::Sh,
            timeout_secs: None,
        };
        let json = serde_json::to_string(&bare).unwrap();
        assert_eq!(
            json,
            r#"{"op":"exec","id":"abcd1234","command":"ls -la","shell":"sh"}"#
        );
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), bare);

        let timed = Request::Exec {
            id: "abcd1234".to_string(),
            command: "make test".to_string(),
            shell: ExecShell::Bash,
            timeout_secs: Some(60),
        };
        let json = serde_json::to_string(&timed).unwrap();
        assert_eq!(
            json,
            r#"{"op":"exec","id":"abcd1234","command":"make test","shell":"bash","timeout_secs":60}"#
        );
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), timed);
    }

    /// The request is closed: an unknown field, a missing field, a shell
    /// outside the set or a negative timeout is refused at parse time.
    #[test]
    fn exec_request_rejects_unknown_and_missing_fields() {
        for bad in [
            r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh","extra":1}"#,
            r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh","cwd":"/tmp"}"#,
            r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh","env":{}}"#,
            r#"{"op":"exec","id":"abcd1234","command":"ls"}"#,
            r#"{"op":"exec","id":"abcd1234","shell":"sh"}"#,
            r#"{"op":"exec","command":"ls","shell":"sh"}"#,
            r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"fish"}"#,
            r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"Sh"}"#,
            r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh","timeout_secs":-1}"#,
            r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh","timeout_secs":"30"}"#,
        ] {
            assert!(
                serde_json::from_str::<Request>(bad).is_err(),
                "must be rejected: {bad}"
            );
        }
    }

    #[test]
    fn exec_shell_and_state_wire_strings_are_pinned() {
        for (shell, text) in [
            (ExecShell::Sh, "sh"),
            (ExecShell::Bash, "bash"),
            (ExecShell::Zsh, "zsh"),
        ] {
            assert_eq!(shell.as_str(), text);
            assert_eq!(
                serde_json::to_string(&shell).unwrap(),
                format!("\"{text}\"")
            );
        }
        for (state, text) in [
            (ExecState::Exited, "exited"),
            (ExecState::Signaled, "signaled"),
            (ExecState::TimedOut, "timed-out"),
            (ExecState::ShellNotFound, "shell-not-found"),
            (ExecState::Busy, "busy"),
        ] {
            let json = format!("\"{text}\"");
            assert_eq!(serde_json::to_string(&state).unwrap(), json);
            assert_eq!(serde_json::from_str::<ExecState>(&json).unwrap(), state);
        }
    }

    /// The reply's exact JSON: every field is always present, an absent
    /// exit code or signal is `null`.
    #[test]
    fn exec_data_json_is_pinned_with_every_field_present() {
        let exited = ExecData {
            state: ExecState::Exited,
            exit_code: Some(0),
            signal: None,
            output: "hi\n".to_string(),
            truncated: false,
            duration_ms: 12,
        };
        let json = serde_json::to_string(&exited).unwrap();
        assert_eq!(
            json,
            r#"{"state":"exited","exit_code":0,"signal":null,"output":"hi\n","truncated":false,"duration_ms":12}"#
        );
        assert_eq!(serde_json::from_str::<ExecData>(&json).unwrap(), exited);

        let busy = ExecData {
            state: ExecState::Busy,
            exit_code: None,
            signal: None,
            output: String::new(),
            truncated: false,
            duration_ms: 0,
        };
        assert_eq!(
            serde_json::to_string(&busy).unwrap(),
            r#"{"state":"busy","exit_code":null,"signal":null,"output":"","truncated":false,"duration_ms":0}"#
        );
    }
}

#[cfg(test)]
mod runner_ops_tests {
    use super::*;

    /// The op names serde itself accepts for [`Request`], read off the
    /// unknown-variant error ("expected one of `a`, `b`, ...").
    fn ops_from_serde() -> Vec<String> {
        let err = serde_json::from_str::<Request>(r#"{"op":"zz_not_an_op"}"#)
            .unwrap_err()
            .to_string();
        let tail = err
            .split("expected one of")
            .nth(1)
            .unwrap_or_else(|| panic!("no `expected one of` list in: {err}"));
        let list = tail.split(" at line").next().unwrap_or(tail);
        list.split('`')
            .enumerate()
            .filter(|(i, _)| i % 2 == 1)
            .map(|(_, s)| s.to_string())
            .collect()
    }

    #[test]
    fn runner_ops_lists_every_request_variant() {
        let mut real = ops_from_serde();
        real.sort();
        let mut listed: Vec<String> = RUNNER_OPS.iter().map(|s| s.to_string()).collect();
        listed.sort();
        assert_eq!(
            listed, real,
            "RUNNER_OPS must list exactly the Request ops: update it when a variant is added"
        );
    }

    #[test]
    fn files_tier_ops_are_runner_ops() {
        for op in FILES_TIER_OPS {
            assert!(RUNNER_OPS.contains(&op), "{op} is not a runner op");
        }
    }

    #[test]
    fn ops_listing_is_one_op_per_line() {
        let out = ops_listing();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines, RUNNER_OPS);
        assert!(out.ends_with('\n'));
    }

    /// kb-cli carries no kb-term dependency, so its doctor keeps its own copy
    /// of the Files-tier op names; pin the copy by text.
    #[test]
    fn kb_cli_doctor_copy_of_files_tier_ops_matches() {
        let src = include_str!("../../kb-cli/src/commands/doctor/term_files.rs");
        let expect = format!(
            "const FILES_TIER_OPS: [&str; 2] = [{:?}, {:?}];",
            FILES_TIER_OPS[0], FILES_TIER_OPS[1]
        );
        assert!(
            src.contains(&expect),
            "kb-cli doctor/term_files.rs must contain `{expect}`"
        );
    }
}

#[cfg(test)]
mod bph_s1_wire_tests {
    use super::*;

    /// A launch without `id` parses (every old caller), and `None` is omitted
    /// on serialise so an old runner never sees the key.
    #[test]
    fn launch_id_is_optional_and_omitted_when_none() {
        let base = r#"{"op":"launch","harness":"claude","argv":null,"resume_sid":null,"cwd":"/w"}"#;
        let old: Request = serde_json::from_str(base).unwrap();
        match &old {
            Request::Launch { id, .. } => assert_eq!(*id, None),
            other => panic!("expected launch, got {other:?}"),
        }
        assert!(!serde_json::to_string(&old).unwrap().contains("\"id\""));
        let with: Request = serde_json::from_str(
            r#"{"op":"launch","harness":"claude","argv":null,"resume_sid":"s1","cwd":"/w","id":"abcd1234"}"#,
        )
        .unwrap();
        match &with {
            Request::Launch { id, .. } => assert_eq!(id.as_deref(), Some("abcd1234")),
            other => panic!("expected launch, got {other:?}"),
        }
        let back: Request = serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(back, with);
    }

    #[test]
    fn the_new_requests_have_exact_wire_forms() {
        let m: Request = serde_json::from_str(r#"{"op":"memory"}"#).unwrap();
        assert_eq!(m, Request::Memory { detail_ids: None });
        assert_eq!(serde_json::to_string(&m).unwrap(), r#"{"op":"memory"}"#);
        let e: Request = serde_json::from_str(r#"{"op":"ended"}"#).unwrap();
        assert_eq!(e, Request::Ended {});
        let p: Request = serde_json::from_str(
            r#"{"op":"pause","id":"abcd1234","reason":"paused_memory","by":"policy"}"#,
        )
        .unwrap();
        match p {
            Request::Pause {
                reason,
                by,
                guards,
                grace_secs,
                ..
            } => {
                assert_eq!(reason, EndReason::PausedMemory);
                assert_eq!(by, EndedBy::Policy);
                assert!(guards.is_none() && grace_secs.is_none());
            }
            other => panic!("expected pause, got {other:?}"),
        }
        // A misspelled sibling is still rejected on the request itself.
        assert!(serde_json::from_str::<Request>(
            r#"{"op":"pause","id":"abcd1234","reason":"paused_memory","by":"policy","gaurds":{}}"#
        )
        .is_err());
    }

    #[test]
    fn pause_guards_default_to_everything_on_and_reject_unknown_keys() {
        let g: PauseGuards = serde_json::from_str("{}").unwrap();
        assert_eq!(g, PauseGuards::default());
        assert!(g.check_viewers && g.check_input && g.check_cpu);
        assert!(g.check_foreground && g.check_composer);
        assert_eq!(
            (g.input_quiet_secs, g.cpu_max_permille, g.sample_gap_secs),
            (300, 20, 5)
        );
        assert!(serde_json::from_str::<PauseGuards>(r#"{"check_nothing":true}"#).is_err());
    }

    #[test]
    fn an_end_reason_from_a_newer_runner_reads_as_unknown() {
        let r: EndReason = serde_json::from_str("\"cosmic_ray\"").unwrap();
        assert_eq!(r, EndReason::Unknown);
        for r in [
            EndReason::Exited,
            EndReason::PausedMemory,
            EndReason::PausedManual,
            EndReason::OomKill,
            EndReason::Signal,
            EndReason::Failed,
        ] {
            assert_eq!(
                serde_json::to_string(&r).unwrap(),
                format!("\"{}\"", r.as_str())
            );
        }
    }

    #[test]
    fn capabilities_name_every_new_op() {
        for op in [
            "memory",
            "ended",
            "pause",
            "set_look",
            "session_holders",
            "outside_check",
            "outside_end",
            "copy",
            "swap",
            "swapped",
            "upload_remove",
        ] {
            assert!(RUNNER_OPS.contains(&op), "{op} missing from RUNNER_OPS");
        }
        for cap in [
            "launch_id",
            "launch_look",
            "memory",
            "ended",
            "pause",
            "ways",
            "exit_records",
            "launch_rules",
            "agents",
            "holders",
            "outside_end",
            "browser",
            "file_delete",
            "runs",
        ] {
            assert!(RUNNER_CAPABILITIES.contains(&cap), "{cap} missing");
        }
    }
}
