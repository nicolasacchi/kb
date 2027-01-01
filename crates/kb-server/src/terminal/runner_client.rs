//! The unix-socket runner client: one JSON request line in, one JSON
//! reply line out, per connection.
//!
//! kb-server holds NO terminal state — every relay is built **per
//! request** from the live config (a path plus a timeout, invariant
//! #13: a config edit restarts the daemon in-process and the next
//! request picks the new socket up). The runner (`kb-termd`) owns
//! tmux, the tap, and the responder.

use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

use super::wire::{
    RunnerReply, RunnerRequest, StreamProfile, EXEC_DEFAULT_TIMEOUT_SECS, EXEC_MAX_TIMEOUT_SECS,
    EXEC_MIN_TIMEOUT_SECS,
};

/// Hard ceiling on one runner reply (a `history`/`read` payload is
/// terminal bytes; the runner truncates at 16 MiB, so a legal reply
/// fits with room for the envelope).
pub(crate) const MAX_REPLY_BYTES: usize = 17 * 1024 * 1024;

/// Largest picture the relay accepts from the runner (the tap's own
/// kitty transmit cap; the runner refuses anything larger itself).
pub(crate) const MAX_MEDIA_BYTES: usize = 32 * 1024 * 1024;

/// Cap on the `media` reply HEADER line (the picture bytes follow it
/// and are bounded by [`MAX_MEDIA_BYTES`]).
const MAX_MEDIA_HEADER_BYTES: usize = 64 * 1024;

/// The `data` of a successful `media` header: how many raw bytes
/// follow. Unknown fields are tolerated so a newer runner stays
/// readable.
#[derive(Debug, Deserialize)]
struct MediaHeader {
    len: u64,
}

/// What the runner answered to a `media` request.
#[derive(Debug)]
pub(crate) enum MediaReply {
    /// The stored picture, exactly the `len` bytes the header promised.
    Bytes(Vec<u8>),
    /// The runner refused (`not-found`, `bad-request`, `too-large`, …).
    Err { code: String, message: String },
}

/// What the runner answered to an `fs_get` request (FXLS).
#[derive(Debug)]
pub(crate) enum FsGetReply {
    /// The chunk: the runner's header and exactly `head.len` raw bytes.
    Chunk {
        head: super::wire::FsGetData,
        bytes: Vec<u8>,
    },
    /// The runner refused (`not-found`, `outside-root`, `not-a-file`, ...).
    Err { code: String, message: String },
}

/// Why a runner call failed. `Unavailable` never carries the socket
/// path (the route handler maps it to a fixed 503 body).
#[derive(Debug)]
pub(crate) enum RunnerError {
    /// Connect or I/O failed: the runner is down or the socket is
    /// missing.
    Unavailable,
    /// The deadline hit before a reply line arrived.
    Timeout,
    /// The reply exceeded [`MAX_REPLY_BYTES`].
    TooLarge,
    /// The reply was not a parseable `RunnerReply` JSON object.
    BadReply,
}

/// What the relay waits beyond an `exec`'s own wall-clock limit: the runner
/// ends an overrunning command, reaps it and writes the reply after the
/// limit has passed.
const EXEC_REPLY_SLACK: Duration = Duration::from_secs(15);

/// A per-request runner client. Cheap: a path plus a timeout, so the
/// handler builds one from the current config for every call.
#[derive(Clone)]
pub(crate) struct UnixRunner {
    path: PathBuf,
    timeout: Duration,
}

/// The per-op relay budget: a floor over the configured base timeout.
///
/// Runner durations from the merged `kb-term` code: `enter` waits up
/// to `enter_max_wait_ms` (5 s) + quiet, `kill` polls the exit-keys
/// grace (5 s default) plus two 2 s supervisory sleeps and a systemctl
/// stop, which has up to 40 s and is followed by a look of 15 s when it gives
/// no answer (`pause` waits for its guards before all that), `launch` stacks the holder poll, anchor polls
/// and up to the 10 s tap wait, and `list` starts one tmux process per
/// session. A flat 5 s base would race successful ops and then
/// report 503 while the runner kept mutating. Input ops (paste,
/// keys) and the other single-step ops use the base; `list` gets 30 s
/// (a large session count is the slow case); `launch`/`kill`/
/// `read`/`history` get 60 s, twice that where a holder is stopped. `exec` is the one op whose floor depends
/// on the request: the command's own limit (as the runner applies it)
/// plus [`EXEC_REPLY_SLACK`].
fn op_budget(req: &RunnerRequest, base: Duration) -> Duration {
    let floor = match req {
        RunnerRequest::Kill { .. } | RunnerRequest::Pause { .. } => Duration::from_secs(120),
        RunnerRequest::Launch { .. }
        | RunnerRequest::Reap { .. }
        | RunnerRequest::Read { .. }
        | RunnerRequest::History { .. } => Duration::from_secs(60),
        RunnerRequest::Enter { .. } => Duration::from_secs(15),
        // TERMLOOK — the runner waits for the terminal's lock, then makes four
        // tmux calls of up to 5 s and one write of up to 2 s, and goes on when
        // the relay hangs up.
        RunnerRequest::SetLook { .. } => Duration::from_secs(30),
        // WAYS-ACT — the runner gives the copy 90 s; typing takes some tmux calls
        // and up to 3 s for the prompt to show it.
        RunnerRequest::Copy { .. } => Duration::from_secs(100),
        RunnerRequest::Swap { .. } | RunnerRequest::Swapped { .. } => Duration::from_secs(30),
        // The runner gives git 10 s, and the disk may be slow.
        RunnerRequest::MakeFolder { .. }
        | RunnerRequest::Place { .. }
        | RunnerRequest::Changed { .. } => Duration::from_secs(30),
        // OWNCOPY — git has 10 s and the count of changed files 5 s; the runner
        // answers a copy that takes longer than 3 s with `making`.
        RunnerRequest::CopyPlan { .. } | RunnerRequest::MakeCopy { .. } => Duration::from_secs(30),
        // FROMREPO: a clone runs on by itself; `gh` has 20 s, and a Stop waits 5 s
        // for what it clears away.
        RunnerRequest::CloneLook { .. }
        | RunnerRequest::MakeClone { .. }
        | RunnerRequest::Clones {}
        | RunnerRequest::CloneAct { .. }
        | RunnerRequest::MyRepos {} => Duration::from_secs(30),
        // SEARCH — the runner stops by itself after 2 s.
        RunnerRequest::Search { .. } => Duration::from_secs(10),
        // The runner reads the body under its own 10 s deadline; the
        // relay's must not be the shorter of the two.
        RunnerRequest::Upload { .. } => Duration::from_secs(10),
        // FXUP — chunked uploads: an 8 MiB chunk body is written then read
        // by the runner under its own deadline; commit hashes up to 32 MiB.
        RunnerRequest::UploadAppend { .. } | RunnerRequest::UploadCommit { .. } => {
            Duration::from_secs(30)
        }
        // FXLS — a chunk read: the runner opens, reads up to 8 MiB and
        // writes it back; a listing walks at most a few thousand entries.
        RunnerRequest::FsGet { .. } | RunnerRequest::FsLs { .. } | RunnerRequest::FsDoc { .. } => {
            Duration::from_secs(30)
        }
        // CHGDIFF — the runner's own git deadline is 10 s, for the list as for
        // one diff, and once more to find the copy a request names. FILERECENT — a bounded depth-3 walk.
        RunnerRequest::FsDiff { .. }
        | RunnerRequest::FsChanges { .. }
        | RunnerRequest::FsCopies { .. }
        | RunnerRequest::FsRecent { .. } => Duration::from_secs(30),
        // TAILCORE — up to a 16 MiB window read from a spinning disk.
        // AGENTS — or a listing of at most a few hundred files on the same disk.
        RunnerRequest::FsTail { .. } | RunnerRequest::FsAgents { .. } => Duration::from_secs(30),
        // DISPREBIND — one `list` walk plus a small file read per terminal.
        RunnerRequest::TermSessions {} => Duration::from_secs(30),
        // Ending one: two looks 3 s apart, then up to 15 s for it to be gone.
        RunnerRequest::OutsideCheck { .. } | RunnerRequest::OutsideEnd { .. } => {
            Duration::from_secs(30)
        }
        // BROWSER — Chromium may be slow to load a page anew or to close.
        RunnerRequest::BrowserTake { .. }
        | RunnerRequest::BrowserGive { .. }
        | RunnerRequest::BrowserInput { .. }
        | RunnerRequest::BrowserForget { .. } => Duration::from_secs(20),
        // RUNS — a start asks the login shell for its PATH, reads every step and
        // waits for the tap; a stop goes from Ctrl-C to signals to the unit.
        RunnerRequest::RunStart { .. }
        | RunnerRequest::RunStop { .. }
        | RunnerRequest::RunClose { .. } => Duration::from_secs(60),
        RunnerRequest::RunPrograms { .. }
        | RunnerRequest::RunList { .. }
        | RunnerRequest::RunGo { .. }
        | RunnerRequest::RunText { .. } => Duration::from_secs(20),
        // The runner gives omp 20 s.
        RunnerRequest::UsageLimits {} => Duration::from_secs(30),
        RunnerRequest::List {} => Duration::from_secs(30),
        RunnerRequest::Memory { .. } | RunnerRequest::Ended {} => Duration::from_secs(30),
        // EXEC — the runner answers only when the command ends or its
        // limit passes, so the relay must outlast that limit.
        RunnerRequest::Exec { timeout_secs, .. } => {
            let limit = timeout_secs
                .unwrap_or(EXEC_DEFAULT_TIMEOUT_SECS)
                .clamp(EXEC_MIN_TIMEOUT_SECS, EXEC_MAX_TIMEOUT_SECS);
            Duration::from_secs(limit) + EXEC_REPLY_SLACK
        }
        _ => base,
    };
    floor.max(base)
}

impl UnixRunner {
    pub(crate) fn new(path: PathBuf, timeout: Duration) -> Self {
        Self { path, timeout }
    }

    /// One request per connection: connect, write one JSON line
    /// (`{"op":"<name>",...}` + `\n`), read one JSON line, close. The
    /// deadline is per-op (see [`op_budget`]): the configured
    /// `self.timeout` is the floor for input ops, and long ops get
    /// budgets that cover their runner durations, so a successful
    /// launch/kill is never raced by a 5 s client timeout while the
    /// runner keeps mutating after a 503.
    pub(crate) async fn call(&self, req: &RunnerRequest) -> Result<RunnerReply, RunnerError> {
        self.call_with_body(req, &[]).await
    }

    /// Like [`call`](Self::call), for an op whose request line is followed
    /// on the same connection by raw bytes (`upload`): write the line, then
    /// exactly `body.len()` bytes, then read one reply line, all under the
    /// op's budget. A runner that refuses before reading the body (bad id,
    /// no such session) replies and closes while the body is still being
    /// written, so a failed body write does NOT end the exchange: the
    /// reply the runner already queued is read and returned.
    pub(crate) async fn call_with_body(
        &self,
        req: &RunnerRequest,
        body: &[u8],
    ) -> Result<RunnerReply, RunnerError> {
        let line = serde_json::to_string(req).map_err(|_| RunnerError::BadReply)?;
        let budget = op_budget(req, self.timeout);
        let outcome = tokio::time::timeout(budget, self.round_trip(line, body)).await;
        match outcome {
            Err(_) => Err(RunnerError::Timeout),
            Ok(Ok(bytes)) => {
                let text = String::from_utf8(bytes).map_err(|_| RunnerError::BadReply)?;
                serde_json::from_str(&text).map_err(|_| RunnerError::BadReply)
            }
            Ok(Err(e)) => Err(e),
        }
    }

    /// Fetch one stored picture. The runner answers one envelope header
    /// line (`{"status":"ok","data":{"len":N}}`) followed by exactly N
    /// raw bytes, or one `err` line with no bytes. The whole exchange
    /// runs under the configured deadline, the header is bounded, and
    /// `len` above [`MAX_MEDIA_BYTES`] is refused before a byte is read.
    pub(crate) async fn media(&self, sha256: &str) -> Result<MediaReply, RunnerError> {
        let line = serde_json::to_string(&RunnerRequest::Media {
            sha256: sha256.to_string(),
        })
        .map_err(|_| RunnerError::BadReply)?;
        match tokio::time::timeout(self.timeout, self.media_round_trip(line)).await {
            Err(_) => Err(RunnerError::Timeout),
            Ok(outcome) => outcome,
        }
    }

    /// Read one chunk of a terminal file (FXLS). The runner answers one
    /// envelope header line carrying the file's `size` and the chunk's
    /// `len`, followed by exactly `len` raw bytes, or one `err` line with
    /// no bytes. The exchange runs under the per-op budget; a `len` above
    /// what was asked for is refused before a byte is read (the runner
    /// is trusted no further than the request).
    pub(crate) async fn fs_get(
        &self,
        id: &str,
        root: &str,
        path: &str,
        offset: u64,
        len: u64,
    ) -> Result<FsGetReply, RunnerError> {
        self.fs_get_in(id, root, path, offset, len, &[]).await
    }

    /// [`fs_get`](Self::fs_get) with the operator's extra browse roots
    /// (BROWSEROOT): `browse_roots` is what a `browse:<n>` root indexes
    /// into, and is omitted from the wire when empty.
    pub(crate) async fn fs_get_in(
        &self,
        id: &str,
        root: &str,
        path: &str,
        offset: u64,
        len: u64,
        browse_roots: &[String],
    ) -> Result<FsGetReply, RunnerError> {
        let req = RunnerRequest::FsGet {
            id: id.to_string(),
            root: root.to_string(),
            path: path.to_string(),
            offset,
            len,
            browse_roots: browse_roots.to_vec(),
        };
        let line = serde_json::to_string(&req).map_err(|_| RunnerError::BadReply)?;
        let budget = op_budget(&req, self.timeout);
        match tokio::time::timeout(budget, self.fs_get_round_trip(line, len)).await {
            Err(_) => Err(RunnerError::Timeout),
            Ok(outcome) => outcome,
        }
    }

    /// Read one document whole, below the folder a session worked in
    /// (KEEPPLANS): the framing of [`fs_get`](Self::fs_get), no terminal.
    pub(crate) async fn fs_doc(&self, cwd: &str, path: &str) -> Result<FsGetReply, RunnerError> {
        let req = RunnerRequest::FsDoc {
            cwd: cwd.to_string(),
            path: path.to_string(),
        };
        let line = serde_json::to_string(&req).map_err(|_| RunnerError::BadReply)?;
        let budget = op_budget(&req, self.timeout);
        let most = super::upload::CHUNK_MAX_BYTES as u64;
        match tokio::time::timeout(budget, self.fs_get_round_trip(line, most)).await {
            Err(_) => Err(RunnerError::Timeout),
            Ok(outcome) => outcome,
        }
    }

    async fn fs_get_round_trip(&self, line: String, asked: u64) -> Result<FsGetReply, RunnerError> {
        let mut stream = tokio::net::UnixStream::connect(&self.path)
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        stream
            .write_all(line.as_bytes())
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        stream
            .write_all(b"\n")
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        let mut reader = tokio::io::BufReader::new(stream);
        let mut header = Vec::new();
        let n = (&mut reader)
            .take((MAX_MEDIA_HEADER_BYTES + 1) as u64)
            .read_until(b'\n', &mut header)
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        if n == 0 {
            return Err(RunnerError::BadReply);
        }
        if header.last() != Some(&b'\n') {
            return Err(if header.len() > MAX_MEDIA_HEADER_BYTES {
                RunnerError::TooLarge
            } else {
                RunnerError::BadReply
            });
        }
        let text = String::from_utf8(header).map_err(|_| RunnerError::BadReply)?;
        let reply: RunnerReply =
            serde_json::from_str(text.trim_end()).map_err(|_| RunnerError::BadReply)?;
        let data = match reply {
            RunnerReply::Err { code, message } => return Ok(FsGetReply::Err { code, message }),
            RunnerReply::Ok { data } => data,
        };
        let head: super::wire::FsGetData =
            serde_json::from_value(data).map_err(|_| RunnerError::BadReply)?;
        if head.len > asked {
            return Err(RunnerError::TooLarge);
        }
        let mut bytes = Vec::new();
        (&mut reader)
            .take(head.len)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        if bytes.len() as u64 != head.len {
            return Err(RunnerError::BadReply);
        }
        Ok(FsGetReply::Chunk { head, bytes })
    }

    async fn media_round_trip(&self, line: String) -> Result<MediaReply, RunnerError> {
        let mut stream = tokio::net::UnixStream::connect(&self.path)
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        stream
            .write_all(line.as_bytes())
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        stream
            .write_all(b"\n")
            .await
            .map_err(|_| RunnerError::Unavailable)?;

        let mut reader = tokio::io::BufReader::new(stream);
        let mut header = Vec::new();
        // `take` over the buffered reader: bytes past the newline stay
        // in the `BufReader` for the body read below.
        let n = (&mut reader)
            .take((MAX_MEDIA_HEADER_BYTES + 1) as u64)
            .read_until(b'\n', &mut header)
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        if n == 0 {
            return Err(RunnerError::BadReply);
        }
        if header.last() != Some(&b'\n') {
            // Either the cap hit before a newline or the runner closed
            // mid-line: both are unreadable replies.
            return Err(if header.len() > MAX_MEDIA_HEADER_BYTES {
                RunnerError::TooLarge
            } else {
                RunnerError::BadReply
            });
        }
        let text = String::from_utf8(header).map_err(|_| RunnerError::BadReply)?;
        let reply: RunnerReply =
            serde_json::from_str(text.trim_end()).map_err(|_| RunnerError::BadReply)?;
        let data = match reply {
            RunnerReply::Err { code, message } => return Ok(MediaReply::Err { code, message }),
            RunnerReply::Ok { data } => data,
        };
        let head: MediaHeader = serde_json::from_value(data).map_err(|_| RunnerError::BadReply)?;
        if head.len > MAX_MEDIA_BYTES as u64 {
            return Err(RunnerError::TooLarge);
        }
        let mut body = Vec::new();
        (&mut reader)
            .take(head.len)
            .read_to_end(&mut body)
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        if body.len() as u64 != head.len {
            return Err(RunnerError::BadReply);
        }
        Ok(MediaReply::Bytes(body))
    }

    async fn round_trip(&self, line: String, body: &[u8]) -> Result<Vec<u8>, RunnerError> {
        let mut stream = tokio::net::UnixStream::connect(&self.path)
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        stream
            .write_all(line.as_bytes())
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        stream
            .write_all(b"\n")
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        if !body.is_empty() {
            // A body write that fails (the runner refused early and
            // closed) falls through to the reply read below: the refusal
            // is the answer, not "unavailable".
            if stream.write_all(body).await.is_ok() {
                let _ = stream.flush().await;
            }
        }

        // Bounded read: the cap is enforced DURING I/O, not after a
        // whole line is buffered. The take adapter caps the bytes the
        // socket yields at `MAX_REPLY_BYTES + 1`, so an oversize
        // reply errors without ever allocating past the cap (the
        // `+1` lets exactly-one-over and way-over both report
        // `TooLarge`). Read chunked until the newline, EOF, or the
        // cap: a bare `read_line` would buffer an unbounded line
        // before the length check.
        let reader = tokio::io::BufReader::new(stream);
        let mut limited = reader.take((MAX_REPLY_BYTES + 1) as u64);
        let mut line = Vec::new();
        let mut chunk = [0u8; 8192];
        let mut saw_newline = false;
        loop {
            let n = limited
                .read(&mut chunk)
                .await
                .map_err(|_| RunnerError::Unavailable)?;
            if n == 0 {
                break;
            }
            let read = &chunk[..n];
            if let Some(pos) = read.iter().position(|&b| b == b'\n') {
                line.extend_from_slice(&read[..=pos]);
                saw_newline = true;
                break;
            }
            line.extend_from_slice(read);
            if line.len() > MAX_REPLY_BYTES {
                return Err(RunnerError::TooLarge);
            }
        }
        if line.is_empty() && !saw_newline {
            // EOF without a reply: the runner dropped the connection.
            return Err(RunnerError::BadReply);
        }
        if line.len() > MAX_REPLY_BYTES {
            return Err(RunnerError::TooLarge);
        }
        Ok(line)
    }
}

/// What the upstream relay hands to the WebSocket layer, one decoded
/// tap.sock envelope. `Binary` bodies are the raw frame bytes (the
/// 8-byte BE offset header + payload, exactly as the tap emitted
/// them); `Text` bodies are the frame's UTF-8 text. Both are relayed
/// byte-for-byte — kb-server never re-chunks, re-orders or inspects
/// the payload. The one change on the way to a browser that asked for it
/// is the compression of large binary frames (`deflate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StreamItem {
    Binary(Vec<u8>),
    Text(String),
}

/// Why opening the upstream stream failed. `NotFound` is the runner's
/// refusal ("no such session"); `TooManyViewers` is its viewer-cap
/// refusal; `Unavailable` is any connect/IO
/// failure (the socket path never leaks into either arm's message).
#[derive(Debug)]
pub(crate) enum StreamError {
    NotFound,
    Unavailable,
    BadReply,
    /// The runner refused the open with `too-many-viewers` (the
    /// per-session viewer cap).
    TooManyViewers,
}

impl StreamError {
    pub(crate) fn message(&self) -> &str {
        match self {
            StreamError::NotFound => "no such terminal",
            StreamError::Unavailable => "runner unavailable",
            StreamError::BadReply => "bad runner reply",
            StreamError::TooManyViewers => "too many viewers on this terminal (too-many-viewers)",
        }
    }
}

/// The upstream relay stream: the `stream` RPC connection after its
/// ok reply. [`TermStream::recv`] decodes tap.sock envelopes off the
/// wire; [`TermStream::send`] frames raw items back (each in its own
/// envelope).
pub(crate) struct TermStream {
    read: tokio::net::unix::OwnedReadHalf,
    write: tokio::net::unix::OwnedWriteHalf,
    /// Decoded envelopes not yet consumed (one `push` can yield many).
    pending: std::collections::VecDeque<StreamItem>,
    /// Raw envelope bytes not yet forming a complete envelope: the
    /// trailing partial of the last read, seeded from the reply-line
    /// leftovers. It survives across `recv` calls, so an envelope
    /// split across reads (or coalesced with a neighbour) always
    /// reassembles — a per-call buffer would drop the second
    /// envelope's head and corrupt the byte stream.
    read_buf: std::collections::VecDeque<u8>,
    /// The viewer id the runner minted for THIS stream and returned in
    /// the ok reply's `data.viewer` (unique per socket, so a second tab
    /// never displaces the first at the tap). C->S bodies carry the
    /// tap's S2C id prefix so `parseS2C` unwraps exactly what the tap
    /// itself would emit.
    viewer: String,
}

/// tap.sock envelope constants — the ONE framing on this connection
/// (`[u32 BE length][u8 kind][body]`, length counts kind+body). kb-term
/// pins the same numbers in `crates/kb-term/src/wire.rs`; the mirror
/// below is local so kb-server grows no kb-term edge.
pub(crate) const ENV_TEXT: u8 = 0;
pub(crate) const ENV_BINARY: u8 = 1;
pub(crate) const ENV_CONTROL: u8 = 2;
pub(crate) const MAX_ENVELOPE_LEN: usize = 1_048_576 + 512;

/// Decode one envelope from the front of `buf`, appending every
/// complete envelope found to `out`. Returns `Err` on a malformed
/// envelope (zero/oversize length, bad kind); a trailing partial
/// envelope stays buffered.
pub(super) fn decode_envelopes(
    buf: &mut std::collections::VecDeque<u8>,
    out: &mut Vec<(u8, Vec<u8>)>,
) -> Result<(), String> {
    loop {
        if buf.len() < 4 {
            return Ok(());
        }
        let mut hdr = [0u8; 4];
        for (i, &b) in buf.iter().take(4).enumerate() {
            hdr[i] = b;
        }
        let len = u32::from_be_bytes(hdr) as usize;
        if len == 0 || len > MAX_ENVELOPE_LEN {
            return Err("bad envelope length".to_string());
        }
        if buf.len() < 4 + len {
            return Ok(());
        }
        let kind = *buf.get(4).unwrap_or(&0);
        if kind != ENV_TEXT && kind != ENV_BINARY && kind != ENV_CONTROL {
            return Err("bad envelope kind".to_string());
        }
        let body: Vec<u8> = (0..len - 1)
            .filter_map(|i| buf.get(5 + i).copied())
            .collect();
        buf.drain(..4 + len);
        out.push((kind, body));
    }
}

/// Frame one item for the splice as the tap's S2C shape
/// (`[idlen][id][frame]`, kind per variant): the tap's `parseS2C`
/// unwraps it exactly as it would a frame the tap itself emitted,
/// and the frame bytes ride verbatim inside the id prefix. A bare
/// JSON body would be misread as a length-prefixed id and close
/// the tap connection, so the prefix is not optional.
fn encode_item(item: &StreamItem, viewer: &str) -> Result<Vec<u8>, String> {
    let viewer_bytes = viewer.as_bytes();
    if viewer_bytes.is_empty() || viewer_bytes.len() > 255 {
        return Err("viewer id must be 1..=255 bytes".to_string());
    }
    let (kind, frame): (u8, &[u8]) = match item {
        StreamItem::Binary(bytes) => (ENV_BINARY, bytes),
        StreamItem::Text(text) => (ENV_TEXT, text.as_bytes()),
    };
    if 1 + 1 + viewer_bytes.len() + frame.len() > MAX_ENVELOPE_LEN {
        return Err("item exceeds the envelope cap".to_string());
    }
    let len = (1 + 1 + viewer_bytes.len() + frame.len()) as u32;
    let mut out = Vec::with_capacity(4 + 1 + 1 + viewer_bytes.len() + frame.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.push(kind);
    out.push(viewer_bytes.len() as u8);
    out.extend_from_slice(viewer_bytes);
    out.extend_from_slice(frame);
    Ok(out)
}

fn strip_s2c_id(body: &[u8]) -> Option<&[u8]> {
    if body.is_empty() {
        return None;
    }
    let id_len = usize::from(body[0]);
    if body.len() < 1 + id_len {
        return None;
    }
    Some(&body[1 + id_len..])
}

impl TermStream {
    /// Read the next decoded item, or `None` at a clean EOF (or on a
    /// malformed envelope / non-UTF-8 text frame: the relay closes).
    /// Unconsumed raw bytes persist in `self.read_buf` across calls,
    /// so an envelope split across reads reassembles and a second
    /// envelope decoded in the same read is never discarded.
    pub(crate) async fn recv(&mut self) -> Option<StreamItem> {
        if let Some(item) = self.pending.pop_front() {
            return Some(item);
        }
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let n = match self.read.read(&mut chunk).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => n,
            };
            self.read_buf.extend(&chunk[..n]);
            let mut decoded = Vec::new();
            if decode_envelopes(&mut self.read_buf, &mut decoded).is_err() {
                return None;
            }
            for (kind, body) in decoded {
                // The runner forwards S->C bodies with their viewer-id
                // prefix; the WebSocket frame is the inner frame alone.
                // Control envelopes are not tap frames — skip them.
                let frame = match strip_s2c_id(&body) {
                    Some(f) => f.to_vec(),
                    None => body,
                };
                let item = match kind {
                    ENV_BINARY => StreamItem::Binary(frame),
                    // A text envelope that is not UTF-8 cannot be
                    // forwarded as a WebSocket text frame: it would
                    // be silently lost, breaking the verbatim relay
                    // claim. Treat it as a stream error instead.
                    ENV_TEXT => match String::from_utf8(frame) {
                        Ok(text) => StreamItem::Text(text),
                        Err(_) => return None,
                    },
                    _ => continue,
                };
                self.pending.push_back(item);
            }
            if let Some(item) = self.pending.pop_front() {
                return Some(item);
            }
        }
    }

    /// Write one item back towards the tap as a single S2C-wrapped
    /// envelope (see [`encode_item`]).
    pub(crate) async fn send(&mut self, item: StreamItem) -> Result<(), StreamError> {
        let bytes = encode_item(&item, &self.viewer).map_err(|_| StreamError::BadReply)?;
        self.write
            .write_all(&bytes)
            .await
            .map_err(|_| StreamError::Unavailable)
    }
}

/// What a browser asks for on the upgrade query: the resume coordinates of
/// a reconnect (`from`, `epoch`, `mseq`), how much history it wants and its
/// profile, forwarded to the runner verbatim. The relay never interprets
/// them, the tap decides resume vs full join. `epoch` and `mseq` are only
/// meaningful with `from`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StreamResume {
    /// Absolute byte offset to resume from; `None` = a full join.
    pub(crate) from: Option<u64>,
    /// The tap stream epoch `from` belongs to.
    pub(crate) epoch: Option<String>,
    /// Newest marker sequence the client applied.
    pub(crate) mseq: Option<u64>,
    /// Most history lines a full join sends; `None` = all of them.
    pub(crate) history: Option<u32>,
    /// `None` = a desktop.
    pub(crate) profile: Option<StreamProfile>,
}

/// Why one dial of the `stream` op did not open.
enum DialError {
    /// An older runner does not know the `history` field.
    HistoryUnknown,
    /// An older runner does not know the `profile` field.
    ProfileUnknown,
    Stream(StreamError),
}

impl From<StreamError> for DialError {
    fn from(e: StreamError) -> Self {
        DialError::Stream(e)
    }
}

impl UnixRunner {
    /// Open the relay stream for `id` (optional resume coordinates): sends
    /// the `stream` request line, reads the ok reply, and returns the
    /// live spliced connection. The runner answers the request line
    /// first, so a runner refusal surfaces here as `NotFound` (or
    /// `BadReply`) rather than mid-relay.
    ///
    /// An older runner refuses a request that names a history or a profile.
    /// It is dialled again without the field it refused: the browser then
    /// gets more history, as it always did from that runner.
    pub(crate) async fn open_stream(
        &self,
        id: &str,
        resume: &StreamResume,
    ) -> Result<TermStream, StreamError> {
        self.open(id, None, resume).await
    }

    /// The same for the small terminal `run` of terminal `id` (RUNS).
    pub(crate) async fn open_run_stream(
        &self,
        id: &str,
        run: &str,
        resume: &StreamResume,
    ) -> Result<TermStream, StreamError> {
        self.open(id, Some(run), resume).await
    }

    async fn open(
        &self,
        id: &str,
        run: Option<&str>,
        resume: &StreamResume,
    ) -> Result<TermStream, StreamError> {
        let mut ask = resume.clone();
        // Each field is reported as unknown only while it is asked for, so
        // this ends after one dial per field and one more.
        loop {
            match self.dial_stream(id, run, &ask).await {
                Ok(stream) => return Ok(stream),
                Err(DialError::HistoryUnknown) => ask.history = None,
                Err(DialError::ProfileUnknown) => ask.profile = None,
                Err(DialError::Stream(e)) => return Err(e),
            }
        }
    }

    /// One connection and one `stream` or `run_stream` request for
    /// [`Self::open`].
    async fn dial_stream(
        &self,
        id: &str,
        run: Option<&str>,
        resume: &StreamResume,
    ) -> Result<TermStream, DialError> {
        let (id, from, epoch) = (id.to_string(), resume.from, resume.epoch.clone());
        let (mseq, history, profile) = (resume.mseq, resume.history, resume.profile);
        let req = match run.map(str::to_string) {
            None => RunnerRequest::Stream {
                id,
                from,
                epoch,
                mseq,
                history,
                profile,
            },
            Some(run) => RunnerRequest::RunStream {
                id,
                run,
                from,
                epoch,
                mseq,
                history,
                profile,
            },
        };
        let line = serde_json::to_string(&req).map_err(|_| StreamError::BadReply)?;
        let mut stream = tokio::net::UnixStream::connect(&self.path)
            .await
            .map_err(|_| StreamError::Unavailable)?;
        stream
            .write_all(line.as_bytes())
            .await
            .map_err(|_| StreamError::Unavailable)?;
        stream
            .write_all(b"\n")
            .await
            .map_err(|_| StreamError::Unavailable)?;
        // Read exactly one reply line (bounded like `round_trip`).
        let (reply, rest) = read_reply_line(&mut stream).await?;
        let text = String::from_utf8(reply).map_err(|_| StreamError::BadReply)?;
        let viewer: String = match serde_json::from_str::<RunnerReply>(text.trim())
            .map_err(|_| StreamError::BadReply)?
        {
            RunnerReply::Ok { data } => {
                // A missing or malformed viewer is a bad reply: never
                // fall back to a shared id (the multi-viewer bug).
                data.get("viewer")
                    .and_then(|v| v.as_str())
                    .filter(|v| valid_viewer_id(v))
                    .map(str::to_string)
                    .ok_or(StreamError::BadReply)?
            }
            RunnerReply::Err { code, .. }
                if code == "not-found" || code == "no-session" || code == "invalid-id" =>
            {
                return Err(StreamError::NotFound.into());
            }
            RunnerReply::Err { code, .. } if code == "too-many-viewers" => {
                return Err(StreamError::TooManyViewers.into());
            }
            RunnerReply::Err { code, message }
                if resume.history.is_some()
                    && code == "bad-request"
                    && message.contains("unknown field `history`") =>
            {
                return Err(DialError::HistoryUnknown);
            }
            RunnerReply::Err { code, message }
                if resume.profile.is_some()
                    && code == "bad-request"
                    && message.contains("unknown field `profile`") =>
            {
                return Err(DialError::ProfileUnknown);
            }
            RunnerReply::Err { .. } => return Err(StreamError::BadReply.into()),
        };
        // Any bytes the reply read buffered past the newline are the
        // first spliced envelopes; seed the stream with them.
        let (pending, read_buf) = decode_seed(rest)?;
        let (read, write) = stream.into_split();
        Ok(TermStream {
            read,
            write,
            pending,
            read_buf,
            viewer,
        })
    }
}

impl UnixRunner {
    /// BROWSER: dial an op whose connection goes on after its reply: the
    /// reply, the bytes that came with it and the connection.
    pub(crate) async fn splice(
        &self,
        req: &RunnerRequest,
    ) -> Result<(RunnerReply, Vec<u8>, tokio::net::UnixStream), RunnerError> {
        let mut line = serde_json::to_vec(req).map_err(|_| RunnerError::BadReply)?;
        line.push(b'\n');
        let mut stream = tokio::net::UnixStream::connect(&self.path)
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        stream
            .write_all(&line)
            .await
            .map_err(|_| RunnerError::Unavailable)?;
        let (reply, rest) = read_reply_line(&mut stream).await.map_err(|e| match e {
            StreamError::Unavailable => RunnerError::Unavailable,
            _ => RunnerError::BadReply,
        })?;
        let reply = serde_json::from_slice(&reply).map_err(|_| RunnerError::BadReply)?;
        Ok((reply, rest, stream))
    }
}

/// The tap's viewer-id grammar (`[a-z0-9:_-]{1,64}`), mirrored here
/// because kb-server takes no kb-term edge.
fn valid_viewer_id(v: &str) -> bool {
    (1..=64).contains(&v.len())
        && v.bytes().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b':' | b'_' | b'-')
        })
}

/// Read one bounded reply line off the stream; returns the line and
/// any bytes already buffered past it.
async fn read_reply_line(
    stream: &mut tokio::net::UnixStream,
) -> Result<(Vec<u8>, Vec<u8>), StreamError> {
    let mut line = Vec::new();
    let mut rest = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(30), stream.read(&mut chunk))
            .await
            .map_err(|_| StreamError::Unavailable)?
            .map_err(|_| StreamError::Unavailable)?;
        if n == 0 {
            return Err(StreamError::BadReply);
        }
        let read = &chunk[..n];
        match read.iter().position(|&b| b == b'\n') {
            Some(pos) => {
                line.extend_from_slice(&read[..=pos]);
                rest.extend_from_slice(&read[pos + 1..]);
                if line.len() > MAX_REPLY_BYTES {
                    return Err(StreamError::BadReply);
                }
                return Ok((line, rest));
            }
            None => {
                line.extend_from_slice(read);
                if line.len() > MAX_REPLY_BYTES {
                    return Err(StreamError::BadReply);
                }
            }
        }
    }
}

/// Decode any envelopes already buffered past the reply line, as
/// `(pending, leftover)`: complete envelopes seed the pending
/// queue; a trailing partial envelope is returned as raw bytes,
/// which seeds the stream's persistent read buffer (the head of
/// the next envelope, never dropped).
fn decode_seed(
    rest: Vec<u8>,
) -> Result<
    (
        std::collections::VecDeque<StreamItem>,
        std::collections::VecDeque<u8>,
    ),
    StreamError,
> {
    let mut out = std::collections::VecDeque::new();
    let mut buf: std::collections::VecDeque<u8> = rest.iter().copied().collect();
    if buf.is_empty() {
        return Ok((out, buf));
    }
    let mut decoded = Vec::new();
    // Same rule as `recv`: a malformed envelope or a non-UTF-8 text
    // body is a stream error (BadReply), never a silent drop.
    decode_envelopes(&mut buf, &mut decoded).map_err(|_| StreamError::BadReply)?;
    for (kind, body) in decoded {
        let frame = strip_s2c_id(&body).map(<[u8]>::to_vec).unwrap_or(body);
        let item = match kind {
            ENV_BINARY => StreamItem::Binary(frame),
            ENV_TEXT => match String::from_utf8(frame) {
                Ok(text) => StreamItem::Text(text),
                Err(_) => return Err(StreamError::BadReply),
            },
            _ => continue,
        };
        out.push_back(item);
    }
    Ok((out, buf))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn serve_one(socket: std::path::PathBuf, reply: String) {
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.write_all(b"\n").await;
        });
    }

    #[tokio::test]
    async fn unix_runner_roundtrips_over_a_real_socket() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        serve_one(sock.clone(), "{\"status\":\"ok\",\"data\":{}}".to_string()).await;
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        let reply = runner.call(&RunnerRequest::List {}).await.unwrap();
        match reply {
            RunnerReply::Ok { data } => assert!(data.is_object()),
            RunnerReply::Err { .. } => panic!("must not err"),
        }
    }

    #[tokio::test]
    async fn silent_server_times_out_within_one_second() {
        // The only runner-client test allowed to wait: the deadline
        // must fire. Paste rides the base budget (heavy ops have
        // per-op floors above 1s in op_budget).
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            // Never answer; hold the connection open.
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        let runner = UnixRunner::new(sock, Duration::from_secs(1));
        let started = std::time::Instant::now();
        let err = runner
            .call(&RunnerRequest::Paste {
                id: "abcd1234".to_string(),
                viewer: "spa".to_string(),
                text: "hi".to_string(),
            })
            .await;
        assert!(matches!(err, Err(RunnerError::Timeout)), "got {err:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn oversize_reply_is_too_large() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        let big = "x".repeat(MAX_REPLY_BYTES + 1);
        let reply = format!("{{\"status\":\"ok\",\"data\":\"{big}\"}}");
        serve_one(sock.clone(), reply).await;
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        assert!(matches!(
            runner.call(&RunnerRequest::List {}).await,
            Err(RunnerError::TooLarge)
        ));
    }

    #[tokio::test]
    async fn absent_socket_is_unavailable_without_leaking_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("absent.sock");
        let runner = UnixRunner::new(missing, Duration::from_secs(5));
        let err = runner.call(&RunnerRequest::List {}).await;
        match err {
            Err(RunnerError::Unavailable) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn malformed_reply_is_bad_reply() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        serve_one(sock.clone(), "not json".to_string()).await;
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        assert!(matches!(
            runner.call(&RunnerRequest::List {}).await,
            Err(RunnerError::BadReply)
        ));
    }

    /// Serve one connection that answers ok only after `delay`.
    async fn serve_one_slowly(socket: std::path::PathBuf, delay: Duration) {
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = stream.read(&mut buf).await;
            tokio::time::sleep(delay).await;
            let _ = stream.write_all(b"{\"status\":\"ok\",\"data\":{}}\n").await;
        });
    }

    /// `call` must apply `op_budget`, not the bare base timeout: with a
    /// 50 ms base and a 200 ms reply, a launch (60 s floor) succeeds and
    /// a paste (base budget) times out.
    #[tokio::test]
    async fn call_applies_the_per_op_budget() {
        let dir = tempfile::tempdir().unwrap();
        let base = Duration::from_millis(50);
        let delay = Duration::from_millis(200);

        let sock = dir.path().join("launch.sock");
        serve_one_slowly(sock.clone(), delay).await;
        let launch = RunnerRequest::Launch {
            harness: super::super::wire::Harness::Omp,
            argv: None,
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: "/work/proj".to_string(),
            cols: None,
            rows: None,
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        };
        let reply = UnixRunner::new(sock, base).call(&launch).await;
        assert!(
            matches!(reply, Ok(RunnerReply::Ok { .. })),
            "launch rides its 60 s floor, got {reply:?}"
        );

        let sock = dir.path().join("paste.sock");
        serve_one_slowly(sock.clone(), delay).await;
        let paste = RunnerRequest::Paste {
            id: "abcd1234".to_string(),
            viewer: "spa".to_string(),
            text: "hi".to_string(),
        };
        let err = UnixRunner::new(sock, base).call(&paste).await;
        assert!(
            matches!(err, Err(RunnerError::Timeout)),
            "paste rides the base budget, got {err:?}"
        );
    }

    /// Per-op budgets: with the default 5 s base, long ops must wait
    /// far longer than 5 s (their runner durations), input ops use the
    /// base, and an operator-raised base always wins over a floor.
    #[test]
    fn fs_ops_get_a_30_second_floor() {
        let base = Duration::from_secs(5);
        let get = RunnerRequest::FsGet {
            id: "abcd1234".to_string(),
            root: "cwd".to_string(),
            path: "a.bin".to_string(),
            offset: 0,
            len: 1,
            browse_roots: Vec::new(),
        };
        assert_eq!(op_budget(&get, base), Duration::from_secs(30));
        let ls = RunnerRequest::FsLs {
            id: "abcd1234".to_string(),
            root: "up".to_string(),
            path: String::new(),
            browse_roots: Vec::new(),
        };
        assert_eq!(op_budget(&ls, base), Duration::from_secs(30));
        let diff = RunnerRequest::FsDiff {
            id: "abcd1234".to_string(),
            path: "a.txt".to_string(),
            base: None,
            copy: None,
        };
        assert_eq!(op_budget(&diff, base), Duration::from_secs(30));
        let changes = RunnerRequest::FsChanges {
            id: "abcd1234".to_string(),
            base: super::super::wire::ChangesBase::Head,
            copy: None,
        };
        assert_eq!(op_budget(&changes, base), Duration::from_secs(30));
        let copies = RunnerRequest::FsCopies {
            id: "abcd1234".to_string(),
        };
        assert_eq!(op_budget(&copies, base), Duration::from_secs(30));
        let recent = RunnerRequest::FsRecent {
            id: "abcd1234".to_string(),
        };
        assert_eq!(op_budget(&recent, base), Duration::from_secs(30));
        let tail = RunnerRequest::FsTail {
            harness: super::super::wire::Harness::Claude,
            session_id: "s1".to_string(),
            cwd: String::new(),
            from: None,
            inode: None,
            max_bytes: None,
            side: None,
        };
        assert_eq!(op_budget(&tail, base), Duration::from_secs(30));
        let agents = RunnerRequest::FsAgents {
            harness: super::super::wire::Harness::Claude,
            session_id: "s1".to_string(),
            cwd: String::new(),
        };
        assert_eq!(op_budget(&agents, base), Duration::from_secs(30));
        assert_eq!(
            op_budget(&RunnerRequest::TermSessions {}, base),
            Duration::from_secs(30)
        );
        assert_eq!(
            op_budget(&RunnerRequest::UsageLimits {}, base),
            Duration::from_secs(30)
        );
        // A longer configured base is never shortened.
        assert_eq!(
            op_budget(&get, Duration::from_secs(90)),
            Duration::from_secs(90)
        );
    }

    #[test]
    fn op_budget_covers_runner_durations() {
        let base = Duration::from_secs(5);
        let launch = RunnerRequest::Launch {
            harness: super::super::wire::Harness::Omp,
            argv: None,
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: "/work/proj".to_string(),
            cols: None,
            rows: None,
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        };
        assert!(op_budget(&launch, base) >= Duration::from_secs(60));
        // FXUP: the chunk ops get a 30 s floor, begin/abort stay on the base.
        let append = RunnerRequest::UploadAppend {
            id: "abcd1234".to_string(),
            upload: "0".repeat(32),
            offset: 0,
            len: 1,
        };
        assert_eq!(op_budget(&append, base), Duration::from_secs(30));
        let commit = RunnerRequest::UploadCommit {
            id: "abcd1234".to_string(),
            upload: "0".repeat(32),
        };
        assert_eq!(op_budget(&commit, base), Duration::from_secs(30));
        let abort = RunnerRequest::UploadAbort {
            id: "abcd1234".to_string(),
            upload: "0".repeat(32),
        };
        assert_eq!(op_budget(&abort, base), base);
        assert!(
            op_budget(
                &RunnerRequest::Kill {
                    id: "abcd1234".to_string(),
                    grace_secs: None
                },
                base
            ) >= Duration::from_secs(120),
            "the runner waits 40 s for systemd and looks for 15 s more"
        );
        assert!(
            op_budget(
                &RunnerRequest::Read {
                    id: "abcd1234".to_string()
                },
                base
            ) >= Duration::from_secs(60)
        );
        assert!(
            op_budget(
                &RunnerRequest::History {
                    id: "abcd1234".to_string()
                },
                base
            ) >= Duration::from_secs(60)
        );
        assert!(
            op_budget(
                &RunnerRequest::Enter {
                    id: "abcd1234".to_string(),
                    viewer: "spa".to_string(),
                    blocked: false,
                    from_composer: true
                },
                base
            ) >= Duration::from_secs(15)
        );
        assert!(op_budget(&RunnerRequest::List {}, base) >= Duration::from_secs(30));
        let look = RunnerRequest::SetLook {
            id: "abcd1234".to_string(),
            look: super::super::wire::Look::Dark,
        };
        assert_eq!(op_budget(&look, base), Duration::from_secs(30));
        let folder = RunnerRequest::MakeFolder {
            parent: "~".to_string(),
            name: "garden".to_string(),
            git: true,
        };
        assert_eq!(op_budget(&folder, base), Duration::from_secs(30));
        let plan = RunnerRequest::CopyPlan {
            cwd: "/w/garden".to_string(),
            name: None,
        };
        assert_eq!(op_budget(&plan, base), Duration::from_secs(30));
        assert_eq!(
            op_budget(&RunnerRequest::MyRepos {}, base),
            Duration::from_secs(30)
        );
        // The runner stops a copy after 90 s.
        let copy = RunnerRequest::Copy {
            sid: "a".into(),
            to_sid: "b".into(),
            before: None,
        };
        assert!(op_budget(&copy, base) > Duration::from_secs(90));
        let swap = RunnerRequest::Swap {
            id: "abcd1234".into(),
            to_sid: "b".into(),
        };
        assert_eq!(op_budget(&swap, base), Duration::from_secs(30));
        // RUNS: a stop goes from Ctrl-C to signals to the unit, which takes long.
        let (id, run) = ("abcd1234".to_string(), "r7k2m9qa4b".to_string());
        let stop = RunnerRequest::RunStop { id, run };
        assert_eq!(op_budget(&stop, base), Duration::from_secs(60));
        // EXEC: the command's own limit plus 15 s, with the runner's
        // default (30) and clamp (1..=120) applied, never below the base.
        let exec = |timeout_secs: Option<u64>| RunnerRequest::Exec {
            id: "abcd1234".to_string(),
            command: "true".to_string(),
            shell: super::super::wire::ExecShell::Sh,
            timeout_secs,
        };
        assert_eq!(op_budget(&exec(None), base), Duration::from_secs(45));
        assert_eq!(op_budget(&exec(Some(1)), base), Duration::from_secs(16));
        assert_eq!(op_budget(&exec(Some(60)), base), Duration::from_secs(75));
        assert_eq!(op_budget(&exec(Some(120)), base), Duration::from_secs(135));
        assert_eq!(op_budget(&exec(Some(0)), base), Duration::from_secs(16));
        assert_eq!(
            op_budget(&exec(Some(u64::MAX)), base),
            Duration::from_secs(135)
        );
        assert_eq!(
            op_budget(&exec(Some(1)), Duration::from_secs(60)),
            Duration::from_secs(60),
            "an operator-raised base wins over a short exec floor"
        );
        assert_eq!(
            op_budget(
                &RunnerRequest::Paste {
                    id: "abcd1234".to_string(),
                    viewer: "spa".to_string(),
                    text: "x".to_string()
                },
                base
            ),
            base,
            "input ops use the base"
        );
        assert_eq!(
            op_budget(&RunnerRequest::List {}, Duration::from_secs(45)),
            Duration::from_secs(45),
            "an operator-raised base wins over the floor"
        );
    }

    /// A reply between the old 4 MiB cap and the current budget
    /// (a full 50k-line scrollback) must round-trip, not TooLarge.
    #[tokio::test]
    async fn five_mib_reply_roundtrips_within_the_budget() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        let big = "x".repeat(5 * 1024 * 1024);
        let reply = format!("{{\"status\":\"ok\",\"data\":\"{big}\"}}");
        serve_one(sock.clone(), reply).await;
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        match runner.call(&RunnerRequest::List {}).await {
            Ok(RunnerReply::Ok { data }) => {
                assert_eq!(data.as_str().map(|s| s.len()), Some(5 * 1024 * 1024));
            }
            other => panic!("5 MiB reply must round-trip, got {other:?}"),
        }
    }

    /// Encode one envelope exactly as the tap would (for the fake
    /// runner below): `[u32 BE length][kind][idlen, id, frame]`.
    fn fake_envelope(kind: u8, viewer: &str, frame: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        body.push(viewer.len() as u8);
        body.extend_from_slice(viewer.as_bytes());
        body.extend_from_slice(frame);
        let mut out = Vec::new();
        out.extend_from_slice(&((1 + body.len()) as u32).to_be_bytes());
        out.push(kind);
        out.extend_from_slice(&body);
        out
    }

    #[tokio::test]
    async fn stream_open_and_recv_decode_tap_envelopes() {
        // A fake runner that answers the `stream` line with ok, then
        // splices two tap envelopes (text / binary). The framing is the
        // tap's own: S->C bodies carry a viewer-id prefix (handed off
        // to `strip_s2c_id`) and the binary frame carries its 8-byte
        // BE offset header inside the frame bytes.
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = stream
                .write_all(b"{\"status\":\"ok\",\"data\":{\"viewer\":\"ws-test0001\"}}\n")
                .await;
            let text = fake_envelope(0, "v", br#"{"t":"ping"}"#);
            let _ = stream.write_all(&text).await;
            let binary = fake_envelope(1, "v", &[0, 0, 0, 0, 0, 0, 0, 3, b'a', b'b', b'c']);
            let _ = stream.write_all(&binary).await;
        });
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        let mut stream = runner
            .open_stream("abcd1234", &StreamResume::default())
            .await
            .expect("open stream");
        let first = tokio::time::timeout(Duration::from_secs(5), stream.recv())
            .await
            .expect("recv 1 deadline")
            .expect("first item");
        assert_eq!(first, StreamItem::Text(r#"{"t":"ping"}"#.to_string()));
        let second = tokio::time::timeout(Duration::from_secs(5), stream.recv())
            .await
            .expect("recv 2 deadline")
            .expect("second item");
        assert_eq!(
            second,
            StreamItem::Binary(vec![0, 0, 0, 0, 0, 0, 0, 3, b'a', b'b', b'c'])
        );
    }

    #[tokio::test]
    async fn stream_open_not_found_surfaces_as_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = stream
                .write_all(
                    b"{\"status\":\"err\",\"code\":\"not-found\",\"message\":\"no session\"}\n",
                )
                .await;
        });
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        match runner
            .open_stream("abcd1234", &StreamResume::default())
            .await
        {
            Err(StreamError::NotFound) => {}
            Ok(_) => panic!("expected NotFound, got Ok"),
            Err(e) => panic!("expected NotFound, got {e:?}"),
        }
    }

    /// An older runner refuses the first field it does not know: the stream
    /// is dialled again without that field and keeps the other one. A runner
    /// that knows both is dialled once.
    #[tokio::test]
    async fn stream_open_drops_only_the_fields_the_runner_does_not_know() {
        const OK: &str = "{\"status\":\"ok\",\"data\":{\"viewer\":\"ws-test0001\"}}\n";
        /// The fields the runner does not know, and whether each dial asks for
        /// (`history`, `profile`).
        type Case = (&'static [&'static str], Vec<(bool, bool)>);
        let cases: [Case; 3] = [
            (&[], vec![(true, true)]),
            (&["profile"], vec![(true, true), (true, false)]),
            (
                &["history", "profile"],
                vec![(true, true), (false, true), (false, false)],
            ),
        ];
        for (unknown, asked) in cases {
            let dir = tempfile::tempdir().unwrap();
            let sock = dir.path().join("runner.sock");
            let listener = tokio::net::UnixListener::bind(&sock).unwrap();
            let dials = asked.len();
            let task = tokio::spawn(async move {
                let mut seen = Vec::new();
                for _ in 0..dials {
                    let (stream, _) = listener.accept().await.unwrap();
                    let mut reader = tokio::io::BufReader::new(stream);
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    let req: serde_json::Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(req["from"], 7, "the resume is asked for each time");
                    let refused = unknown.iter().find(|f| req.get(**f).is_some());
                    let reply = match refused {
                        Some(f) => format!("{{\"status\":\"err\",\"code\":\"bad-request\",\"message\":\"bad request: unknown field `{f}`, expected one of `id`, `from`, `epoch`, `mseq`\"}}\n"),
                        None => OK.to_string(),
                    };
                    reader.write_all(reply.as_bytes()).await.unwrap();
                    seen.push((req["history"] == 2000, req["profile"] == "phone"));
                }
                seen
            });
            let runner = UnixRunner::new(sock, Duration::from_secs(5));
            let resume = StreamResume {
                from: Some(7),
                history: Some(2000),
                profile: Some(StreamProfile::Phone),
                ..StreamResume::default()
            };
            let opened = runner.open_stream("abcd1234", &resume).await;
            assert!(opened.is_ok(), "{unknown:?}: {:?}", opened.err());
            assert_eq!(task.await.unwrap(), asked, "{unknown:?}");
        }
    }

    #[test]
    fn stream_framing_mirrors_t7_golden_envelope_bytes() {
        // Byte-level pin against the upstream goldens: the tap's
        // `env_ssc_text.hex` / `env_ssc_binary.hex` decode through this
        // module's decoder, with the viewer id singled out by
        // `strip_s2c_id`.
        let decode = |hex: &str| {
            let hex = hex.trim();
            assert_eq!(hex.len() % 2, 0, "hex golden must be even-length");
            let mut bytes = Vec::new();
            for i in (0..hex.len()).step_by(2) {
                bytes.push(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
            }
            let mut buf: std::collections::VecDeque<u8> = bytes.iter().copied().collect();
            let mut out = Vec::new();
            decode_envelopes(&mut buf, &mut out).unwrap();
            out
        };
        let text = decode(include_str!(
            "../../../kb-term/tests/golden/env_ssc_text.hex"
        ));
        assert_eq!(text.len(), 1);
        assert_eq!(text[0].0, ENV_TEXT);
        let frame = strip_s2c_id(&text[0].1).unwrap();
        assert_eq!(frame, br#"{"t":"ping"}"#);
        let binary = decode(include_str!(
            "../../../kb-term/tests/golden/env_ssc_binary.hex"
        ));
        assert_eq!(binary.len(), 1);
        assert_eq!(binary[0].0, ENV_BINARY);
        // The 8-byte BE offset header rides inside the frame bytes.
        let frame = strip_s2c_id(&binary[0].1).unwrap();
        assert_eq!(frame.len(), 8 + 2);
        assert_eq!(u64::from_be_bytes(frame[..8].try_into().unwrap()), 258);
        assert_eq!(&frame[8..], b"hi");
    }

    /// Fake runner answering one `stream` line with `reply`, then
    /// handing back the first bytes the client writes.
    async fn open_with_reply(
        reply: &'static str,
    ) -> (
        Result<TermStream, StreamError>,
        tokio::task::JoinHandle<Vec<u8>>,
        tempfile::TempDir,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = stream.write_all(reply.as_bytes()).await;
            let mut chunk = [0u8; 4096];
            match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await {
                Ok(Ok(n)) => chunk[..n].to_vec(),
                _ => Vec::new(),
            }
        });
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        let opened = runner
            .open_stream("abcd1234", &StreamResume::default())
            .await;
        (opened, task, dir)
    }

    #[tokio::test]
    async fn a_too_many_viewers_refusal_is_its_own_stream_error_not_a_bad_reply() {
        let reply = "{\"status\":\"err\",\"code\":\"too-many-viewers\",\"message\":\"full\"}\n";
        let (opened, _task, _dir) = open_with_reply(reply).await;
        assert!(
            matches!(opened, Err(StreamError::TooManyViewers)),
            "got {:?}",
            opened.err()
        );
        // Any other unknown code stays a bad reply.
        let other = "{\"status\":\"err\",\"code\":\"weird\",\"message\":\"x\"}\n";
        let (opened, _task, _dir) = open_with_reply(other).await;
        assert!(matches!(opened, Err(StreamError::BadReply)));
        assert!(StreamError::TooManyViewers
            .message()
            .contains("too-many-viewers"));
    }

    #[tokio::test]
    async fn stream_send_prefixes_the_per_stream_viewer_not_the_session_id() {
        let (opened, task, _dir) =
            open_with_reply("{\"status\":\"ok\",\"data\":{\"viewer\":\"ws-aaaa1111\"}}\n").await;
        let mut stream = opened.expect("open");
        stream
            .send(StreamItem::Binary(vec![9]))
            .await
            .expect("send");
        let got = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("fake deadline")
            .unwrap();
        let mut buf: std::collections::VecDeque<u8> = got.iter().copied().collect();
        let mut out = Vec::new();
        decode_envelopes(&mut buf, &mut out).unwrap();
        assert_eq!(out.len(), 1);
        let body = &out[0].1;
        assert_eq!(body[0] as usize, "ws-aaaa1111".len());
        assert_eq!(
            &body[1..12],
            b"ws-aaaa1111",
            "per-stream viewer in the prefix"
        );
        assert_ne!(&body[1..9], b"abcd1234", "never the session id");
    }

    #[tokio::test]
    async fn stream_open_without_a_valid_viewer_is_a_bad_reply() {
        for reply in [
            "{\"status\":\"ok\",\"data\":{}}\n",
            "{\"status\":\"ok\",\"data\":{\"viewer\":\"\"}}\n",
            "{\"status\":\"ok\",\"data\":{\"viewer\":\"Bad Id\"}}\n",
        ] {
            let (opened, _task, _dir) = open_with_reply(reply).await;
            assert!(
                matches!(opened, Err(StreamError::BadReply)),
                "reply {reply:?} must be BadReply"
            );
        }
    }

    #[test]
    fn stream_send_frames_each_item_as_one_envelope() {
        // C->S bodies carry the tap's S2C viewer-id prefix (handed off
        // to `parseS2C` on the tap side), with the frame bytes verbatim
        // inside it. A bare body here would close the tap connection.
        let binary = StreamItem::Binary(vec![1, 2, 3]);
        let bytes = encode_item(&binary, "v").unwrap();
        let mut buf: std::collections::VecDeque<u8> = bytes.iter().copied().collect();
        let mut out = Vec::new();
        decode_envelopes(&mut buf, &mut out).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, ENV_BINARY);
        let body = &out[0].1;
        assert_eq!(body[0], 1, "idlen carries the viewer id");
        assert_eq!(&body[1..2], b"v", "the viewer id rides with the frame");
        assert_eq!(strip_s2c_id(body).unwrap(), &[1, 2, 3]);
        let text = StreamItem::Text("hello".to_string());
        let bytes = encode_item(&text, "abcd1234").unwrap();
        let mut buf: std::collections::VecDeque<u8> = bytes.iter().copied().collect();
        let mut out = Vec::new();
        decode_envelopes(&mut buf, &mut out).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, ENV_TEXT);
        let body = &out[0].1;
        assert_eq!(body[0], 8);
        assert_eq!(&body[1..9], b"abcd1234");
        assert_eq!(strip_s2c_id(body).unwrap(), b"hello");
    }

    #[tokio::test]
    async fn stream_recv_reassembles_envelopes_split_across_reads() {
        // Regression: a per-call decode buffer dropped the trailing
        // partial of one read, so an envelope split across reads
        // (or two envelopes coalesced in one read) corrupted the
        // stream. The persistent buffer must deliver both items in
        // order, byte-for-byte, however the bytes were chunked.
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = stream
                .write_all(b"{\"status\":\"ok\",\"data\":{\"viewer\":\"ws-test0001\"}}\n")
                .await;
            let text = fake_envelope(0, "v", br#"{"t":"ping"}"#);
            let binary = fake_envelope(1, "v", &[0, 0, 0, 0, 0, 0, 0, 3, b'a', b'b', b'c']);
            let mut all = text;
            all.extend_from_slice(&binary);
            // One byte at a time: every read boundary is a split
            // inside an envelope.
            for byte in all {
                if stream.write_all(std::slice::from_ref(&byte)).await.is_err() {
                    return;
                }
                tokio::task::yield_now().await;
            }
        });
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        let mut stream = runner
            .open_stream("abcd1234", &StreamResume::default())
            .await
            .expect("open stream");
        let first = tokio::time::timeout(Duration::from_secs(5), stream.recv())
            .await
            .expect("recv 1 deadline")
            .expect("first item");
        assert_eq!(first, StreamItem::Text(r#"{"t":"ping"}"#.to_string()));
        let second = tokio::time::timeout(Duration::from_secs(5), stream.recv())
            .await
            .expect("recv 2 deadline")
            .expect("second item");
        assert_eq!(
            second,
            StreamItem::Binary(vec![0, 0, 0, 0, 0, 0, 0, 3, b'a', b'b', b'c'])
        );
    }

    #[test]
    fn decode_seed_rejects_non_utf8_text_instead_of_dropping_it() {
        // Mirrors `recv`: a text envelope past the reply newline that
        // is not UTF-8 is a stream error, not a silently lost frame.
        let bad = fake_envelope(0, "v", &[0xff, 0xfe, 0xfd]);
        assert!(matches!(decode_seed(bad), Err(StreamError::BadReply)));
    }

    #[test]
    fn decode_seed_keeps_trailing_partial() {
        // Bytes past the reply newline that form only a partial
        // envelope must survive as the read-buffer seed — not be
        // dropped with the per-call buffer that used to lose them.
        let full = fake_envelope(0, "v", br#"{"t":"ping"}"#);
        let binary = fake_envelope(1, "v", &[0, 0, 0, 0, 0, 0, 0, 3, b'a', b'b', b'c']);
        let split = binary.len() / 2;
        let mut rest = full.clone();
        rest.extend_from_slice(&binary[..split]);
        let (pending, leftover) = decode_seed(rest).expect("valid seed");
        assert_eq!(
            pending.into_iter().collect::<Vec<_>>(),
            vec![StreamItem::Text(r#"{"t":"ping"}"#.to_string())]
        );
        let leftover: Vec<u8> = leftover.into_iter().collect();
        assert_eq!(
            leftover,
            binary[..split].to_vec(),
            "the partial envelope head must seed the read buffer"
        );
    }

    async fn serve_raw(socket: std::path::PathBuf, reply: Vec<u8>) {
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = stream.write_all(&reply).await;
        });
    }

    const SHA: &str = "abababababababababababababababababababababababababababababababab";

    #[tokio::test]
    async fn media_reads_the_header_then_exactly_len_raw_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        // The body deliberately holds a newline and a NUL: the bytes are
        // raw, never line-framed.
        let body: Vec<u8> = vec![0x89, b'P', b'N', b'G', b'\n', 0, 7, b'\n'];
        let mut reply = format!(
            "{{\"v\":1,\"id\":null,\"status\":\"ok\",\"data\":{{\"len\":{}}}}}\n",
            body.len()
        )
        .into_bytes();
        reply.extend_from_slice(&body);
        serve_raw(sock.clone(), reply).await;
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        match runner.media(SHA).await.unwrap() {
            MediaReply::Bytes(got) => assert_eq!(got, body),
            MediaReply::Err { code, .. } => panic!("unexpected err {code}"),
        }
    }

    #[tokio::test]
    async fn media_err_reply_carries_the_runner_code() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        serve_raw(
            sock.clone(),
            b"{\"status\":\"err\",\"code\":\"not-found\",\"message\":\"no such picture\"}\n"
                .to_vec(),
        )
        .await;
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        match runner.media(SHA).await.unwrap() {
            MediaReply::Err { code, message } => {
                assert_eq!(code, "not-found");
                assert_eq!(message, "no such picture");
            }
            MediaReply::Bytes(_) => panic!("must not be bytes"),
        }
    }

    #[tokio::test]
    async fn media_len_over_the_cap_is_too_large_without_reading_a_body() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        let reply = format!(
            "{{\"status\":\"ok\",\"data\":{{\"len\":{}}}}}\n",
            MAX_MEDIA_BYTES + 1
        );
        serve_raw(sock.clone(), reply.into_bytes()).await;
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        assert!(matches!(
            runner.media(SHA).await,
            Err(RunnerError::TooLarge)
        ));
    }

    #[tokio::test]
    async fn media_short_body_is_a_bad_reply() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        // Promises 10 bytes, delivers 3, then closes.
        let mut reply = b"{\"status\":\"ok\",\"data\":{\"len\":10}}\n".to_vec();
        reply.extend_from_slice(b"abc");
        serve_raw(sock.clone(), reply).await;
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        assert!(matches!(
            runner.media(SHA).await,
            Err(RunnerError::BadReply)
        ));
    }

    #[tokio::test]
    async fn media_unterminated_oversize_header_is_too_large() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        serve_raw(sock.clone(), vec![b'x'; MAX_MEDIA_HEADER_BYTES + 100]).await;
        let runner = UnixRunner::new(sock, Duration::from_secs(5));
        assert!(matches!(
            runner.media(SHA).await,
            Err(RunnerError::TooLarge)
        ));
    }

    #[tokio::test]
    async fn media_silent_runner_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        let runner = UnixRunner::new(sock, Duration::from_secs(1));
        assert!(matches!(runner.media(SHA).await, Err(RunnerError::Timeout)));
    }
}
