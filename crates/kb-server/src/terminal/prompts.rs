//! The terminal prompt queue (kbt2 PQSTORE): a daemon-owned, per-project
//! ledger of saved to-do prompts (`kb-term-prompts/1`).
//!
//! This module only STORES the queue and never talks to a terminal. An item is
//! sent by the SPA through the existing REST paste, or, when the operator
//! marked it "send when done", once by [`super::when_done`], which steps the
//! item through [`Op::Step`].
//!
//! Routes (`/api/term-prompts[/{project}[/{item}[/send]]]`, deliberately outside
//! `/api/terms/...` so no `{id}` route can shadow them) are terminal-tier
//! routes: every handler runs [`gate`] (mutations) or [`gate_read`] (GET)
//! first, so token callers are refused and loopback does not bypass. The
//! ledger is mutated ONLY here, under ONE daemon-wide async lock held across
//! the load-modify-write and the emit (the file IO itself runs on the blocking
//! pool; no other `.await` happens while the guard is held), and written tmp
//! file -> fsync -> rename so a crash leaves the old or the new file, never a
//! torn one. A mutation that leaves a project with no items REMOVES its file
//! (the project is back to rev 0), so the `MAX_PROJECTS` cap recovers; clients
//! treat any rev change, a regression included, as "reload".
//!
//! The document is `{"schema":"kb-term-prompts/1","project","rev","items":[…]}`,
//! stamped `kb-term-prompts/2` for as long as an item carries a `when_done`
//! mark ([`schema_for`]): a daemon from before the mark would drop it on its
//! next write, and with it the only record that a message may have been sent.
//! It refuses a `/2` file instead and leaves it alone.
//! The `Vec` order IS the order (the wire's `order` is the index, so no stored
//! field can drift); `rev` bumps by 1 per durable mutation and is the ETag. An
//! unknown schema or corrupt JSON is refused with a typed 500 and the file is
//! left untouched, never silently reset.
//!
//! Prompt text is operator-authored content: it is never logged, never
//! indexed, never put in an event and never echoed in a problem `detail`; the
//! `Debug` impls of every type that carries it elide it.

use std::fmt;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxPath, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::paths::KbPaths;
use kb_core::slate::SlateSlug;
use serde::{Deserialize, Serialize};

use crate::middleware::Identity;
use crate::state::KbHandles;
use crate::terminal::gate::{
    gate, gate_read, Problem, ERR_TERMINAL_BAD_REQUEST, ERR_TERMINAL_PAYLOAD_TOO_LARGE,
};
use crate::terminal::when_done;

/// The on-disk schema string.
pub const SCHEMA: &str = "kb-term-prompts/1";
/// The one of a document in which an item is marked "send when done".
pub const SCHEMA_V2: &str = "kb-term-prompts/2";
/// Longest prompt, in bytes after trimming.
pub const MAX_TEXT_BYTES: usize = 8192;
/// Most items per project, done items included.
pub const MAX_ITEMS: usize = 100;
/// Most projects with a ledger file.
pub const MAX_PROJECTS: usize = 64;
/// Largest request body any route here parses.
pub const MAX_BODY_BYTES: usize = 16 * 1024;

/// `urn:kb:errors:bad-text` — the prompt text is empty, too long or has a NUL.
pub(crate) const ERR_BAD_TEXT: &str = "urn:kb:errors:bad-text";
/// `urn:kb:errors:queue-full` — the project already holds `MAX_ITEMS` items.
pub(crate) const ERR_QUEUE_FULL: &str = "urn:kb:errors:queue-full";
/// `urn:kb:errors:too-many-projects` — `MAX_PROJECTS` ledgers already exist.
pub(crate) const ERR_TOO_MANY_PROJECTS: &str = "urn:kb:errors:too-many-projects";
/// `urn:kb:errors:prompt-not-found` — no such item in the project's queue.
pub(crate) const ERR_PROMPT_NOT_FOUND: &str = "urn:kb:errors:prompt-not-found";
/// `urn:kb:errors:prompts-stale` — `If-Match` named an old revision (412).
pub(crate) const ERR_PROMPTS_STALE: &str = "urn:kb:errors:prompts-stale";
/// `urn:kb:errors:prompt-going-out` — the daemon is sending the item right now,
/// so it cannot be changed, taken back or removed (409).
pub(crate) const ERR_PROMPT_GOING_OUT: &str = "urn:kb:errors:prompt-going-out";
/// `urn:kb:errors:prompt-not-marked` — the item does not wait to be sent (409).
pub(crate) const ERR_PROMPT_NOT_MARKED: &str = "urn:kb:errors:prompt-not-marked";
/// `urn:kb:errors:prompt-line-taken` — another text may stand in the input line
/// of the terminal, so this one was not sent now (409).
pub(crate) const ERR_PROMPT_LINE_TAKEN: &str = "urn:kb:errors:prompt-line-taken";
/// `urn:kb:errors:precondition-required` — a PATCH without `If-Match` (428).
pub(crate) const ERR_PRECONDITION_REQUIRED: &str = "urn:kb:errors:precondition-required";
/// `urn:kb:errors:prompts-corrupt` — the ledger file is unreadable or has an
/// unknown schema; it is left untouched (500).
pub(crate) const ERR_PROMPTS_CORRUPT: &str = "urn:kb:errors:prompts-corrupt";
/// `urn:kb:errors:prompts-io` — the ledger could not be written (500).
pub(crate) const ERR_PROMPTS_IO: &str = "urn:kb:errors:prompts-io";

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

// Where an item stands that the operator marked "send when done". `armed`: it
// waits. `sending`: it is on its way. `unsure`: it may have been sent, only the
// operator can tell. `written`: it stands in the input line without its Enter.
// `ended`: it was not sent and will not be (`why` says it).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WhenDoneState {
    Armed,
    Sending,
    Unsure,
    Written,
    Ended,
}

// Why an armed item waits although no turn may be running (`asks` to
// `earlier`, never stored), or why it ended (`closed` to `refused`). `unsent`: a
// line was begun in the terminal. `other-text`: a text of dispatch may stand
// there. `helpers`: the turn is over, but the agent's own agents work on.
// `stopped`: the turn failed; it goes after one that ends well. `you-stopped`:
// a person stopped the turn; it goes after the next one.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WhenDoneWhy {
    Asks,
    JustTyped,
    Unsent,
    OtherText,
    Helpers,
    Unlinked,
    NoTurnYet,
    Unreachable,
    Earlier,
    Stopped,
    YouStopped,
    Closed,
    Restarted,
    Paused,
    OtherSession,
    SessionEnded,
    TooOld,
    Refused,
}

// The mark: into which terminal and session, since when, and where it stands.
// The same shape on disk and on the wire.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhenDone {
    pub term_id: String,
    pub session_id: String,
    pub armed_at: i64,
    pub state: WhenDoneState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub why: Option<WhenDoneWhy>,
}

// One queued prompt on the wire. `order` is the index in the queue.
// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, Serialize)]
pub struct PromptItem {
    pub id: String,
    pub text: String,
    pub created_at: i64,
    pub done_at: Option<i64>,
    pub order: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub when_done: Option<WhenDone>,
}

impl fmt::Debug for PromptItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PromptItem")
            .field("id", &self.id)
            .field("text", &format_args!("<{} bytes elided>", self.text.len()))
            .field("created_at", &self.created_at)
            .field("done_at", &self.done_at)
            .field("order", &self.order)
            .field("when_done", &self.when_done)
            .finish()
    }
}

// One project's whole queue.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct PromptList {
    pub project: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    pub items: Vec<PromptItem>,
}

// One item that is marked, in whatever project's queue it is, with that
// queue's revision.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct MarkedPrompt {
    pub project: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    pub item: PromptItem,
}

// Every marked item of every project.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct MarkedPrompts {
    pub items: Vec<MarkedPrompt>,
}

// `POST` body. `arm`: the terminal it goes into when the agent there is done.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptAdd {
    pub text: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub arm: Option<String>,
}

impl fmt::Debug for PromptAdd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PromptAdd")
            .field("text", &format_args!("<{} bytes elided>", self.text.len()))
            .field("arm", &self.arm)
            .finish()
    }
}

// `PATCH` body: at least one field. `position` is the new index in the
// queue, clamped to the last slot. `arm` marks the item as `PromptAdd` does,
// `disarm: true` takes the mark off again.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptPatch {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub text: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub done: Option<bool>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub position: Option<u32>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub arm: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub disarm: Option<bool>,
}

impl fmt::Debug for PromptPatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PromptPatch")
            .field("text", &self.text.as_ref().map(|t| t.len()))
            .field("done", &self.done)
            .field("position", &self.position)
            .field("arm", &self.arm)
            .field("disarm", &self.disarm)
            .finish()
    }
}

// The `term.prompts` SSE payload: the project and its new revision, never
// any text. A client refetches the list.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermPromptsEvent {
    pub project: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
}

// ---------------------------------------------------------------------------
// The store (sync; the handlers hold the daemon-wide lock around it)
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize)]
struct StoredItem {
    id: String,
    text: String,
    created_at: i64,
    #[serde(default)]
    done_at: Option<i64>,
    /// Last and left out while there is none, so a queue without a mark is
    /// written byte for byte as before the mark existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    when_done: Option<WhenDone>,
}

impl fmt::Debug for StoredItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredItem")
            .field("id", &self.id)
            .field("text", &format_args!("<{} bytes elided>", self.text.len()))
            .finish()
    }
}

impl StoredItem {
    fn is_going_out(&self) -> bool {
        self.when_done
            .as_ref()
            .is_some_and(|w| w.state == WhenDoneState::Sending)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Doc {
    schema: String,
    project: String,
    rev: u64,
    items: Vec<StoredItem>,
}

impl Doc {
    fn empty(slug: &SlateSlug) -> Self {
        Doc {
            schema: SCHEMA.to_string(),
            project: slug.as_str().to_string(),
            rev: 0,
            items: Vec::new(),
        }
    }

    fn to_list(&self) -> PromptList {
        PromptList {
            project: self.project.clone(),
            rev: self.rev,
            items: self
                .items
                .iter()
                .enumerate()
                .map(|(i, it)| PromptItem {
                    id: it.id.clone(),
                    text: it.text.clone(),
                    created_at: it.created_at,
                    done_at: it.done_at,
                    order: u32::try_from(i).unwrap_or(u32::MAX),
                    when_done: it.when_done.clone(),
                })
                .collect(),
        }
    }
}

/// The schema string `items` are written under. Derived from them at every
/// write, never remembered: the document whose last mark goes is a `/1` again.
fn schema_for(items: &[StoredItem]) -> &'static str {
    if items.iter().any(|i| i.when_done.is_some()) {
        SCHEMA_V2
    } else {
        SCHEMA
    }
}

/// Why a store operation refused. Carries no prompt text.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StoreError {
    BadText(&'static str),
    QueueFull,
    TooManyProjects,
    NotFound,
    /// The item is being sent at this moment.
    GoingOut,
    /// The item does not stand where the step expects it.
    NotMarked,
    Stale {
        current: u64,
    },
    Corrupt,
    Io,
}

/// The terminal a marked item goes into, and the session that was verified in
/// it when the operator marked it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub term_id: String,
    pub session_id: String,
    /// Decides which texts can go unseen; not stored.
    pub harness: String,
}

impl Target {
    fn mark(self, now: i64) -> WhenDone {
        WhenDone {
            term_id: self.term_id,
            session_id: self.session_id,
            armed_at: now,
            state: WhenDoneState::Armed,
            why: None,
        }
    }
}

/// What a PATCH does to the mark of its item.
pub(crate) enum Mark {
    Keep,
    Arm(Target),
    Take,
}

/// Where the daemon moves a marked item to.
pub(crate) enum Step {
    Stands(WhenDoneState, Option<WhenDoneWhy>),
    /// The text and its Enter went: done, and marked no more.
    Sent,
}

/// One mutation.
pub(crate) enum Op {
    Add {
        text: String,
        arm: Option<Target>,
    },
    Patch {
        id: String,
        text: Option<String>,
        done: Option<bool>,
        position: Option<u32>,
        mark: Mark,
    },
    Delete {
        id: String,
    },
    /// The daemon's own move of a marked item, taken only while the item still
    /// stands at `from`: of two that want to send it, one gets it.
    Step {
        id: String,
        from: WhenDoneState,
        to: Step,
    },
}

/// What [`apply`] did. `changed` is false for a no-op PATCH (no rev bump,
/// no file write, no event).
#[derive(Debug)]
pub(crate) struct Applied {
    pub list: PromptList,
    pub changed: bool,
}

/// Trim and bound a prompt: `1..=MAX_TEXT_BYTES` bytes after trim, no NUL.
/// (UTF-8 is guaranteed by the `String` the JSON decoder produced; invalid
/// UTF-8 never reaches here, the body is refused as malformed.)
pub(crate) fn validate_text(raw: &str) -> Result<String, StoreError> {
    if raw.contains('\0') {
        return Err(StoreError::BadText("prompt text must not contain NUL"));
    }
    let t = raw.trim();
    if t.is_empty() {
        return Err(StoreError::BadText("prompt text must not be empty"));
    }
    if t.len() > MAX_TEXT_BYTES {
        return Err(StoreError::BadText("prompt text is over 8192 bytes"));
    }
    Ok(t.to_string())
}

/// The prefix of a prompt's id.
const ID_PREFIX: &str = "q_";

/// `prefix` plus 12 lowercase hex (48 random bits).
pub(crate) fn mint_id(prefix: &str) -> Result<String, StoreError> {
    let mut b = [0u8; 6];
    getrandom::fill(&mut b).map_err(|_| StoreError::Io)?;
    let mut s = String::with_capacity(prefix.len() + 12);
    s.push_str(prefix);
    for byte in b {
        s.push_str(&format!("{byte:02x}"));
    }
    Ok(s)
}

/// True iff `s` has the minted id shape `q_<12 lowercase hex>`.
pub(crate) fn is_valid_item_id(s: &str) -> bool {
    is_minted_id(ID_PREFIX, s)
}

/// True iff `s` has the shape [`mint_id`] gives for `prefix`.
pub(super) fn is_minted_id(prefix: &str, s: &str) -> bool {
    s.strip_prefix(prefix).is_some_and(|hex| {
        hex.len() == 12
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn load_doc(paths: &KbPaths, slug: &SlateSlug) -> Result<Doc, StoreError> {
    let path = paths.term_prompts_file(slug);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Doc::empty(slug)),
        Err(_) => {
            tracing::warn!(project = %slug, "term-prompts: ledger unreadable");
            return Err(StoreError::Io);
        }
    };
    // The serde error is dropped on purpose: it must not become a log line
    // or a response detail.
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc)
            if (doc.schema == SCHEMA || doc.schema == SCHEMA_V2)
                && doc.project == slug.as_str() =>
        {
            Ok(doc)
        }
        _ => {
            tracing::warn!(
                project = %slug,
                "term-prompts: ledger refused (corrupt or unknown schema), left untouched"
            );
            Err(StoreError::Corrupt)
        }
    }
}

/// Write a file only its owner can read: tmp file -> fsync -> rename (->
/// best-effort directory fsync). Creates the directory.
pub(super) fn write_private(final_path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = final_path
        .parent()
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let mut tmp_name = final_path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp_path = std::path::PathBuf::from(tmp_name);
    let write = || -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp_path, final_path)?;
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    };
    let out = write();
    if out.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    out
}

fn save_doc(paths: &KbPaths, slug: &SlateSlug, doc: &Doc) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(doc).map_err(|_| StoreError::Io)?;
    write_private(&paths.term_prompts_file(slug), &bytes).map_err(|_| {
        tracing::warn!(project = %slug, "term-prompts: ledger write failed");
        StoreError::Io
    })
}

/// Remove a project's ledger file (absent is fine), then best-effort fsync
/// the directory.
fn remove_doc(paths: &KbPaths, slug: &SlateSlug) -> Result<(), StoreError> {
    match std::fs::remove_file(paths.term_prompts_file(slug)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            tracing::warn!(project = %slug, "term-prompts: ledger remove failed");
            return Err(StoreError::Io);
        }
    }
    if let Ok(d) = std::fs::File::open(paths.term_prompts_dir()) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Ledger files in the directory (a `.tmp` leftover is not a project).
fn count_projects(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
                .count()
        })
        .unwrap_or(0)
}

/// The projects that have a ledger file. A name no route accepts is left out.
pub(super) fn projects(paths: &KbPaths) -> Vec<SlateSlug> {
    let Ok(dir) = std::fs::read_dir(paths.term_prompts_dir()) else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| {
            let name = e.file_name();
            SlateSlug::new(name.to_str()?.strip_suffix(".json")?).ok()
        })
        .collect()
}

/// Read one project's queue (rev 0 and no items when it has no file).
pub(crate) fn read_list(paths: &KbPaths, slug: &SlateSlug) -> Result<PromptList, StoreError> {
    Ok(load_doc(paths, slug)?.to_list())
}

/// Apply one mutation to a project's ledger. The CALLER holds the
/// daemon-wide lock. `if_match` is the revision the client saw (`None` =
/// unconditional: only an add and an unconditional delete pass `None`).
pub(crate) fn apply(
    paths: &KbPaths,
    slug: &SlateSlug,
    if_match: Option<u64>,
    op: Op,
    now: i64,
) -> Result<Applied, StoreError> {
    let mut doc = load_doc(paths, slug)?;
    if let Some(seen) = if_match {
        if seen != doc.rev {
            return Err(StoreError::Stale { current: doc.rev });
        }
    }
    let mut changed = false;
    match op {
        Op::Add { text: raw, arm } => {
            let text = validate_text(&raw)?;
            if let Some(target) = &arm {
                when_done::sendable(&target.harness, &text).map_err(StoreError::BadText)?;
            }
            if doc.items.len() >= MAX_ITEMS {
                return Err(StoreError::QueueFull);
            }
            // A saved ledger always has rev >= 1, so rev 0 = "no file yet".
            if doc.rev == 0 && count_projects(&paths.term_prompts_dir()) >= MAX_PROJECTS {
                return Err(StoreError::TooManyProjects);
            }
            doc.items.push(StoredItem {
                id: mint_id(ID_PREFIX)?,
                text,
                created_at: now,
                done_at: None,
                when_done: arm.map(|target| target.mark(now)),
            });
            changed = true;
        }
        Op::Patch {
            id,
            text,
            done,
            position,
            mark,
        } => {
            let text = text.as_deref().map(validate_text).transpose()?;
            let idx = doc
                .items
                .iter()
                .position(|i| i.id == id)
                .ok_or(StoreError::NotFound)?;
            if doc.items[idx].is_going_out()
                && (text.is_some() || done.is_some() || !matches!(mark, Mark::Keep))
            {
                return Err(StoreError::GoingOut);
            }
            if let Some(t) = text {
                if doc.items[idx].text != t {
                    doc.items[idx].text = t;
                    // The operator marked the other text.
                    doc.items[idx].when_done = None;
                    changed = true;
                }
            }
            match done {
                Some(true) if doc.items[idx].done_at.is_none() => {
                    doc.items[idx].done_at = Some(now);
                    doc.items[idx].when_done = None;
                    changed = true;
                }
                Some(false) if doc.items[idx].done_at.is_some() => {
                    doc.items[idx].done_at = None;
                    changed = true;
                }
                _ => {}
            }
            match mark {
                Mark::Keep => {}
                Mark::Take => {
                    if doc.items[idx].when_done.take().is_some() {
                        changed = true;
                    }
                }
                Mark::Arm(target) => {
                    let item = &mut doc.items[idx];
                    when_done::sendable(&target.harness, &item.text)
                        .map_err(StoreError::BadText)?;
                    let armed = item.when_done.as_ref().is_some_and(|w| {
                        w.state == WhenDoneState::Armed
                            && w.term_id == target.term_id
                            && w.session_id == target.session_id
                    });
                    if !armed {
                        item.when_done = Some(target.mark(now));
                        item.done_at = None;
                        changed = true;
                    }
                }
            }
            if let Some(p) = position {
                let target = (p as usize).min(doc.items.len() - 1);
                if target != idx {
                    let item = doc.items.remove(idx);
                    doc.items.insert(target, item);
                    changed = true;
                }
            }
        }
        Op::Delete { id } => {
            let idx = doc
                .items
                .iter()
                .position(|i| i.id == id)
                .ok_or(StoreError::NotFound)?;
            if doc.items[idx].is_going_out() {
                return Err(StoreError::GoingOut);
            }
            doc.items.remove(idx);
            changed = true;
        }
        Op::Step { id, from, to } => {
            let item = doc
                .items
                .iter_mut()
                .find(|i| i.id == id)
                .ok_or(StoreError::NotFound)?;
            let Some(mark) = item.when_done.as_mut().filter(|w| w.state == from) else {
                return Err(StoreError::NotMarked);
            };
            match to {
                Step::Stands(state, why) => {
                    mark.state = state;
                    mark.why = why;
                }
                Step::Sent => {
                    item.when_done = None;
                    item.done_at = Some(now);
                }
            }
            changed = true;
        }
    }
    if changed && doc.items.is_empty() {
        // An emptied queue frees its slot under `MAX_PROJECTS`: the file is
        // removed and the project is back to "no file yet" (rev 0). Clients
        // treat ANY rev change, a regression included, as a reload.
        remove_doc(paths, slug)?;
        doc.rev = 0;
        tracing::debug!(project = %slug, "term-prompts: ledger emptied and removed");
    } else if changed {
        doc.rev += 1;
        doc.schema = schema_for(&doc.items).to_string();
        save_doc(paths, slug, &doc)?;
        tracing::debug!(project = %slug, rev = doc.rev, "term-prompts: ledger mutated");
    }
    Ok(Applied {
        list: doc.to_list(),
        changed,
    })
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

pub(crate) fn no_store(mut resp: Response<Body>) -> Response<Body> {
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub(super) fn with_etag(mut resp: Response<Body>, rev: u64) -> Response<Body> {
    if let Ok(v) = HeaderValue::from_str(&format!("\"{rev}\"")) {
        resp.headers_mut().insert(header::ETAG, v);
    }
    resp
}

pub(crate) fn problem(
    urn: &'static str,
    status: StatusCode,
    title: &'static str,
    detail: &str,
) -> Response<Body> {
    no_store(Problem::response(urn, status, title, detail.to_string()))
}

#[derive(Serialize)]
struct StaleBody<'a> {
    r#type: &'static str,
    title: &'static str,
    status: u16,
    detail: &'a str,
    rev: u64,
}

/// The 412 problem body: the standard problem fields plus a typed numeric
/// `rev` (the revision the server holds now), so a client never parses prose.
/// `what` names the changed thing.
pub(super) fn stale_problem(urn: &'static str, what: &str, current: u64) -> Response<Body> {
    let detail = format!("{what} changed; the current revision is {current}");
    let body = StaleBody {
        r#type: urn,
        title: "Precondition Failed",
        status: StatusCode::PRECONDITION_FAILED.as_u16(),
        detail: &detail,
        rev: current,
    };
    let payload = serde_json::to_string(&body).unwrap_or_else(|_| "{}".to_string());
    no_store(
        (
            StatusCode::PRECONDITION_FAILED,
            [(header::CONTENT_TYPE, "application/problem+json")],
            payload,
        )
            .into_response(),
    )
}

pub(crate) fn bad_request(detail: &str) -> Response<Body> {
    problem(
        ERR_TERMINAL_BAD_REQUEST,
        StatusCode::BAD_REQUEST,
        "Bad Request",
        detail,
    )
}

fn list_response(status: StatusCode, list: &PromptList) -> Response<Body> {
    match serde_json::to_vec(list) {
        Ok(bytes) => {
            let mut resp =
                (status, [(header::CONTENT_TYPE, "application/json")], bytes).into_response();
            resp = no_store(resp);
            with_etag(resp, list.rev)
        }
        Err(_) => problem(
            ERR_PROMPTS_IO,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "could not encode the prompt queue",
        ),
    }
}

fn store_error_response(e: StoreError) -> Response<Body> {
    match e {
        StoreError::BadText(why) => {
            problem(ERR_BAD_TEXT, StatusCode::BAD_REQUEST, "Bad Request", why)
        }
        StoreError::QueueFull => problem(
            ERR_QUEUE_FULL,
            StatusCode::CONFLICT,
            "Conflict",
            "this project's prompt queue is full (100 items, done items included)",
        ),
        StoreError::TooManyProjects => problem(
            ERR_TOO_MANY_PROJECTS,
            StatusCode::CONFLICT,
            "Conflict",
            "too many projects have a prompt queue (64)",
        ),
        StoreError::NotFound => problem(
            ERR_PROMPT_NOT_FOUND,
            StatusCode::NOT_FOUND,
            "Not Found",
            "no such prompt in this project's queue",
        ),
        StoreError::GoingOut => problem(
            ERR_PROMPT_GOING_OUT,
            StatusCode::CONFLICT,
            "Conflict",
            "This message is being sent right now.",
        ),
        StoreError::NotMarked => problem(
            ERR_PROMPT_NOT_MARKED,
            StatusCode::CONFLICT,
            "Conflict",
            "This message does not wait to be sent any more.",
        ),
        StoreError::Stale { current } => with_etag(
            stale_problem(ERR_PROMPTS_STALE, "the queue", current),
            current,
        ),
        StoreError::Corrupt => problem(
            ERR_PROMPTS_CORRUPT,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "the prompt ledger is unreadable or has an unknown schema; it was left untouched",
        ),
        StoreError::Io => problem(
            ERR_PROMPTS_IO,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "the prompt ledger could not be read or written",
        ),
    }
}

/// A bad project slug is a 400 here, before any path join.
#[allow(clippy::result_large_err)]
fn parse_slug(project: &str) -> Result<SlateSlug, Response<Body>> {
    SlateSlug::new(project).map_err(|_| {
        bad_request("invalid project slug (expected 1-64 characters of a-z, 0-9, `_`, `-`)")
    })
}

#[allow(clippy::result_large_err)]
fn check_item_id(item: &str) -> Result<(), Response<Body>> {
    if is_valid_item_id(item) {
        Ok(())
    } else {
        Err(bad_request("invalid prompt id"))
    }
}

pub(super) enum IfMatch {
    Absent,
    Rev(u64),
    Malformed,
}

/// `If-Match: "<rev>"` (a bare number and a `W/` prefix are tolerated).
pub(super) fn parse_if_match(headers: &HeaderMap) -> IfMatch {
    let Some(raw) = headers.get(header::IF_MATCH) else {
        return IfMatch::Absent;
    };
    let Ok(s) = raw.to_str() else {
        return IfMatch::Malformed;
    };
    let s = s.trim();
    let s = s.strip_prefix("W/").unwrap_or(s);
    let s = s.trim_matches('"');
    match s.parse::<u64>() {
        Ok(rev) => IfMatch::Rev(rev),
        Err(_) => IfMatch::Malformed,
    }
}

#[allow(clippy::result_large_err)]
pub(crate) fn parse_body<T: serde::de::DeserializeOwned>(
    body: &Bytes,
) -> Result<T, Response<Body>> {
    if body.len() > MAX_BODY_BYTES {
        return Err(problem(
            ERR_TERMINAL_PAYLOAD_TOO_LARGE,
            StatusCode::PAYLOAD_TOO_LARGE,
            "Payload Too Large",
            "request body over 16 KiB",
        ));
    }
    serde_json::from_slice(body).map_err(|_| bad_request("malformed request body"))
}

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Emit `term.prompts` `{project, rev}` for one durable mutation, or because
/// what a marked item waits for is another thing now (the same `rev`).
pub(super) fn emit_changed(state: &KbHandles, list: &PromptList) {
    let ev = TermPromptsEvent {
        project: list.project.clone(),
        rev: list.rev,
    };
    state.bus.emit(
        "term.prompts",
        serde_json::to_value(&ev).unwrap_or(serde_json::Value::Null),
    );
}

/// Run one mutation to completion in ONE detached task: take the daemon-wide
/// lock, apply on the blocking pool, emit, release. The caller only awaits the
/// task's `JoinHandle`, so a client that disconnects mid-request can never
/// leave the file written but the event unsent, or the lock half-released. A
/// panicked or cancelled task is an `Io` refusal.
///
/// The rows of the terminals list count the marked items, so the pages are told
/// of every terminal whose count changed.
pub(super) async fn change(
    state: &Arc<KbHandles>,
    slug: &SlateSlug,
    if_match: Option<u64>,
    op: Op,
) -> Result<Applied, StoreError> {
    let owner = Arc::clone(state);
    let paths = Arc::clone(&state.paths);
    let slug = slug.clone();
    let task = tokio::spawn(async move {
        let guard = owner.terminals.prompts_lock.lock().await;
        let joined =
            tokio::task::spawn_blocking(move || apply(&paths, &slug, if_match, op, now_unix()))
                .await;
        let out = joined.unwrap_or(Err(StoreError::Io));
        if let Ok(applied) = &out {
            if applied.changed {
                let moved = owner.terminals.when_done.note(&applied.list);
                emit_changed(&owner, &applied.list);
                for term in moved {
                    super::events::emit_row_changed(&owner, &term);
                }
            }
        }
        drop(guard);
        out
    });
    task.await.unwrap_or(Err(StoreError::Io))
}

/// [`change`] for a route: the answer is the queue.
async fn mutate(
    state: &Arc<KbHandles>,
    slug: &SlateSlug,
    if_match: Option<u64>,
    op: Op,
    ok_status: StatusCode,
) -> Response<Body> {
    match change(state, slug, if_match, op).await {
        Ok(mut applied) => {
            // One that was marked while the agent is free goes at once.
            state.terminals.when_done.wake();
            state.terminals.when_done.explain(&mut applied.list);
            list_response(ok_status, &applied.list)
        }
        Err(e) => store_error_response(e),
    }
}

/// `GET /api/term-prompts/{project}` — the queue, with its `ETag`.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath(project): AxPath<String>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let slug = match parse_slug(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    answer_list(&state, slug).await
}

async fn answer_list(state: &Arc<KbHandles>, slug: SlateSlug) -> Response<Body> {
    // A rename is atomic, so a reader never sees a torn file; no lock.
    let paths = Arc::clone(&state.paths);
    match tokio::task::spawn_blocking(move || read_list(&paths, &slug)).await {
        Ok(Ok(mut list)) => {
            state.terminals.when_done.explain(&mut list);
            list_response(StatusCode::OK, &list)
        }
        Ok(Err(e)) => store_error_response(e),
        Err(_) => store_error_response(StoreError::Io),
    }
}

/// `GET /api/term-prompts` — every item marked "send when done", of all
/// projects: a terminal's messages may stand in any of their queues.
pub async fn marked(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let mut items = Vec::new();
    for mut list in when_done::lists(&state).await {
        state.terminals.when_done.explain(&mut list);
        let (project, rev) = (list.project, list.rev);
        items.extend(
            list.items
                .into_iter()
                .filter(|i| i.when_done.is_some())
                .map(|item| MarkedPrompt {
                    project: project.clone(),
                    rev,
                    item,
                }),
        );
    }
    no_store(axum::Json(MarkedPrompts { items }).into_response())
}

/// `POST /api/term-prompts/{project}/{item}/send` — "Send now" for a marked
/// item: the daemon's own way of sending it, without waiting for the end of the
/// turn. Answers the queue.
pub async fn send(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath((project, item)): AxPath<(String, String)>,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let slug = match parse_slug(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if let Err(e) = check_item_id(&item) {
        return e;
    }
    // Detached like `change`: a client that goes away must not leave the text
    // in the input line with nobody to press its Enter.
    let (owner, queue) = (Arc::clone(&state), slug.clone());
    let sent = tokio::spawn(async move { when_done::send_now(&owner, &queue, &item).await });
    match sent.await {
        Ok(Ok(())) => answer_list(&state, slug).await,
        Ok(Err(when_done::NotSent::Store(e))) => store_error_response(e),
        Ok(Err(when_done::NotSent::Waits(why))) => {
            let (urn, status, detail) = when_done::refusal(why);
            let title = status.canonical_reason().unwrap_or("Conflict");
            problem(urn, status, title, detail)
        }
        Err(_) => store_error_response(StoreError::Io),
    }
}

/// `POST /api/term-prompts/{project}` — append `{text, arm?}` (201). No
/// `If-Match`: adds commute.
pub async fn add(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath(project): AxPath<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let slug = match parse_slug(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let parsed: PromptAdd = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let arm = match parsed.arm {
        None => None,
        Some(term) => match when_done::target(&state, &term) {
            Ok(target) => Some(target),
            Err(e) => return e,
        },
    };
    let op = Op::Add {
        text: parsed.text,
        arm,
    };
    mutate(&state, &slug, None, op, StatusCode::CREATED).await
}

/// `PATCH /api/term-prompts/{project}/{item}` — edit text, mark done, reorder,
/// or put "send when done" on it and take that off. `If-Match` REQUIRED (428
/// without, 412 when stale).
pub async fn patch(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath((project, item)): AxPath<(String, String)>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let slug = match parse_slug(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if let Err(e) = check_item_id(&item) {
        return e;
    }
    let rev = match parse_if_match(&headers) {
        IfMatch::Rev(r) => r,
        IfMatch::Absent => {
            return problem(
                ERR_PRECONDITION_REQUIRED,
                StatusCode::PRECONDITION_REQUIRED,
                "Precondition Required",
                "PATCH requires an `If-Match` header carrying the queue's ETag",
            )
        }
        IfMatch::Malformed => return bad_request("malformed If-Match header"),
    };
    let parsed: PromptPatch = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    if parsed.text.is_none()
        && parsed.done.is_none()
        && parsed.position.is_none()
        && parsed.arm.is_none()
        && parsed.disarm.is_none()
    {
        return bad_request(
            "PATCH needs at least one of `text`, `done`, `position`, `arm`, `disarm`",
        );
    }
    let mark = match (parsed.arm, parsed.disarm == Some(true)) {
        (None, false) => Mark::Keep,
        (None, true) => Mark::Take,
        (Some(_), true) => return bad_request("`arm` and `disarm` exclude each other"),
        (Some(_), false) if parsed.done == Some(true) => {
            return bad_request("an item that is done cannot wait to be sent")
        }
        (Some(term), false) => match when_done::target(&state, &term) {
            Ok(target) => Mark::Arm(target),
            Err(e) => return e,
        },
    };
    mutate(
        &state,
        &slug,
        Some(rev),
        Op::Patch {
            id: item,
            text: parsed.text,
            done: parsed.done,
            position: parsed.position,
            mark,
        },
        StatusCode::OK,
    )
    .await
}

/// `DELETE /api/term-prompts/{project}/{item}` — remove an item and answer
/// the queue. Honours `If-Match` when present (412 when stale).
pub async fn delete(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath((project, item)): AxPath<(String, String)>,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let slug = match parse_slug(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if let Err(e) = check_item_id(&item) {
        return e;
    }
    let rev = match parse_if_match(&headers) {
        IfMatch::Rev(r) => Some(r),
        IfMatch::Absent => None,
        IfMatch::Malformed => return bad_request("malformed If-Match header"),
    };
    mutate(&state, &slug, rev, Op::Delete { id: item }, StatusCode::OK).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tracing_subscriber::fmt::MakeWriter;

    const SENTINEL: &str = "synthetic-prompt-sentinel-77ab";

    fn fixture() -> (tempfile::TempDir, KbPaths, SlateSlug) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        (tmp, paths, SlateSlug::new("proj").unwrap())
    }

    fn add(paths: &KbPaths, slug: &SlateSlug, text: &str) -> Result<Applied, StoreError> {
        apply(paths, slug, None, add_op(text, None), 1_000)
    }

    fn add_op(text: &str, arm: Option<Target>) -> Op {
        Op::Add {
            text: text.to_string(),
            arm,
        }
    }

    fn target() -> Target {
        Target {
            term_id: "abcd1234".into(),
            session_id: "s1".into(),
            harness: "claude".into(),
        }
    }

    fn mark_op(id: &str, mark: Mark) -> Op {
        Op::Patch {
            id: id.to_string(),
            text: None,
            done: None,
            position: None,
            mark,
        }
    }

    fn step(id: &str, from: WhenDoneState, to: Step) -> Op {
        Op::Step {
            id: id.to_string(),
            from,
            to,
        }
    }

    fn schema_on_disk(paths: &KbPaths, slug: &SlateSlug) -> String {
        let bytes = std::fs::read(paths.term_prompts_file(slug)).unwrap();
        let raw: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        raw["schema"].as_str().unwrap().to_string()
    }

    fn ids(list: &PromptList) -> Vec<String> {
        list.items.iter().map(|i| i.id.clone()).collect()
    }

    fn patch_op(id: &str, text: Option<&str>, done: Option<bool>, pos: Option<u32>) -> Op {
        Op::Patch {
            id: id.to_string(),
            text: text.map(String::from),
            done,
            position: pos,
            mark: Mark::Keep,
        }
    }

    #[test]
    fn roundtrip_orders_by_index_and_leaves_no_tmp_file() {
        let (_t, paths, slug) = fixture();
        assert_eq!(read_list(&paths, &slug).unwrap().rev, 0);
        add(&paths, &slug, "  first  ").unwrap();
        let l = add(&paths, &slug, "second").unwrap().list;
        assert_eq!(l.rev, 2);
        assert_eq!(l.project, "proj");
        assert_eq!(l.items[0].text, "first", "text is stored trimmed");
        assert_eq!(l.items[0].order, 0);
        assert_eq!(l.items[1].order, 1);
        assert!(is_valid_item_id(&l.items[0].id), "{}", l.items[0].id);
        assert_ne!(l.items[0].id, l.items[1].id);
        // A fresh read sees the same thing from disk.
        let again = read_list(&paths, &slug).unwrap();
        assert_eq!(ids(&again), ids(&l));
        // The on-disk document is exactly the schema, with no stored order.
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(paths.term_prompts_file(&slug)).unwrap())
                .unwrap();
        assert_eq!(raw["schema"], SCHEMA);
        assert_eq!(raw["rev"], 2);
        assert!(raw["items"][0].get("order").is_none());
        let names: Vec<String> = std::fs::read_dir(paths.term_prompts_dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["proj.json".to_string()], "no tmp left behind");
    }

    #[test]
    fn unknown_schema_and_corrupt_json_are_refused_and_left_untouched() {
        let (_t, paths, slug) = fixture();
        std::fs::create_dir_all(paths.term_prompts_dir()).unwrap();
        let file = paths.term_prompts_file(&slug);
        for body in [
            &b"{\"schema\":\"kb-term-prompts/3\",\"project\":\"proj\",\"rev\":3,\"items\":[]}"[..],
            &b"{not json"[..],
            &b"{\"schema\":\"kb-term-prompts/1\",\"project\":\"other\",\"rev\":3,\"items\":[]}"[..],
        ] {
            std::fs::write(&file, body).unwrap();
            assert_eq!(read_list(&paths, &slug).unwrap_err(), StoreError::Corrupt);
            assert_eq!(add(&paths, &slug, "x").unwrap_err(), StoreError::Corrupt);
            let r = apply(
                &paths,
                &slug,
                Some(3),
                Op::Delete {
                    id: "q_000000000000".into(),
                },
                1,
            );
            assert_eq!(r.unwrap_err(), StoreError::Corrupt);
            assert_eq!(
                std::fs::read(&file).unwrap(),
                body,
                "file must be untouched"
            );
        }
    }

    #[test]
    fn a_queue_without_a_mark_is_written_as_before_the_mark_existed() {
        let (_t, paths, slug) = fixture();
        std::fs::create_dir_all(paths.term_prompts_dir()).unwrap();
        let file = paths.term_prompts_file(&slug);
        let old = |rev: u64, first: &str, second: &str| {
            format!(
                "{{\"schema\":\"kb-term-prompts/1\",\"project\":\"proj\",\"rev\":{rev},\"items\":[\
                 {{\"id\":\"q_{first}\",\"text\":\"a\",\"created_at\":1,\"done_at\":null}},\
                 {{\"id\":\"q_{second}\",\"text\":\"a\",\"created_at\":1,\"done_at\":null}}]}}"
            )
        };
        let (a, b) = ("000000000001", "000000000002");
        std::fs::write(&file, old(3, a, b)).unwrap();
        let swap = patch_op(&format!("q_{a}"), None, None, Some(1));
        apply(&paths, &slug, Some(3), swap, 9).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), old(4, b, a));
    }

    #[test]
    fn a_marked_queue_has_the_schema_an_older_daemon_refuses_until_the_mark_goes() {
        let (_t, paths, slug) = fixture();
        let l = apply(&paths, &slug, None, add_op("go on", Some(target())), 7)
            .unwrap()
            .list;
        let id = l.items[0].id.clone();
        let mark = l.items[0].when_done.clone().expect("a mark");
        assert_eq!((mark.state, mark.armed_at), (WhenDoneState::Armed, 7));
        assert_eq!(schema_on_disk(&paths, &slug), SCHEMA_V2);
        // Read back from disk, the mark is the same one.
        assert_eq!(
            read_list(&paths, &slug).unwrap().items[0].when_done,
            Some(mark)
        );
        // Marking it again changes nothing, and it keeps its place in the line.
        let again = apply(&paths, &slug, None, mark_op(&id, Mark::Arm(target())), 9).unwrap();
        assert!(!again.changed);
        apply(&paths, &slug, None, mark_op(&id, Mark::Take), 9).unwrap();
        assert_eq!(schema_on_disk(&paths, &slug), SCHEMA);
    }

    #[test]
    fn another_text_or_done_takes_the_mark_off() {
        let (_t, paths, slug) = fixture();
        for change in [(Some("other words"), None), (None, Some(true))] {
            let l = apply(&paths, &slug, None, add_op("go on", Some(target())), 7)
                .unwrap()
                .list;
            let id = l.items.last().unwrap().id.clone();
            let l = apply(
                &paths,
                &slug,
                None,
                patch_op(&id, change.0, change.1, None),
                8,
            )
            .unwrap()
            .list;
            assert_eq!(l.items.last().unwrap().when_done, None, "{change:?}");
        }
    }

    #[test]
    fn an_item_on_its_way_out_is_nobody_elses() {
        let (_t, paths, slug) = fixture();
        let l = apply(&paths, &slug, None, add_op("go on", Some(target())), 7)
            .unwrap()
            .list;
        let id = l.items[0].id.clone();
        let take = || {
            step(
                &id,
                WhenDoneState::Armed,
                Step::Stands(WhenDoneState::Sending, None),
            )
        };
        apply(&paths, &slug, None, take(), 8).unwrap();
        assert_eq!(
            apply(&paths, &slug, None, take(), 8).unwrap_err(),
            StoreError::NotMarked,
            "only one sends it"
        );
        for op in [
            patch_op(&id, Some("other"), None, None),
            patch_op(&id, None, Some(true), None),
            mark_op(&id, Mark::Take),
            mark_op(&id, Mark::Arm(target())),
            Op::Delete { id: id.clone() },
        ] {
            assert_eq!(
                apply(&paths, &slug, None, op, 8).unwrap_err(),
                StoreError::GoingOut
            );
        }
        let l = apply(
            &paths,
            &slug,
            None,
            step(&id, WhenDoneState::Sending, Step::Sent),
            9,
        )
        .unwrap()
        .list;
        assert_eq!(l.items[0].done_at, Some(9));
        assert_eq!(l.items[0].when_done, None);
    }

    #[test]
    fn a_text_that_needs_somebody_at_the_screen_is_not_marked() {
        let (_t, paths, slug) = fixture();
        for text in ["@src/main.rs explain", "/model", "/compact\nand go on"] {
            assert!(
                matches!(
                    apply(&paths, &slug, None, add_op(text, Some(target())), 7),
                    Err(StoreError::BadText(_))
                ),
                "{text}"
            );
            let id = add(&paths, &slug, text).unwrap().list.items[0].id.clone();
            assert!(matches!(
                apply(&paths, &slug, None, mark_op(&id, Mark::Arm(target())), 8),
                Err(StoreError::BadText(_))
            ));
            apply(&paths, &slug, None, Op::Delete { id }, 9).unwrap();
        }
        assert!(apply(&paths, &slug, None, add_op("/compact", Some(target())), 7).is_ok());
    }

    #[test]
    fn text_bounds_are_exact() {
        let (_t, paths, slug) = fixture();
        assert!(matches!(
            add(&paths, &slug, ""),
            Err(StoreError::BadText(_))
        ));
        assert!(matches!(
            add(&paths, &slug, " \n\t "),
            Err(StoreError::BadText(_))
        ));
        assert!(add(&paths, &slug, "a").is_ok(), "1 byte is the floor");
        assert!(add(&paths, &slug, &"a".repeat(8192)).is_ok(), "8192 passes");
        assert!(matches!(
            add(&paths, &slug, &"a".repeat(8193)),
            Err(StoreError::BadText(_))
        ));
        // The cap is on the trimmed text.
        let padded = format!("  {}  ", "a".repeat(8192));
        assert!(add(&paths, &slug, &padded).is_ok());
        assert!(matches!(
            add(&paths, &slug, "a\0b"),
            Err(StoreError::BadText(_))
        ));
        // Multi-byte text counts bytes, not chars: 4097 two-byte chars.
        assert!(matches!(
            add(&paths, &slug, &"é".repeat(4097)),
            Err(StoreError::BadText(_))
        ));
        assert!(add(&paths, &slug, &"é".repeat(4096)).is_ok());
        // A refused add never bumped the revision.
        assert_eq!(read_list(&paths, &slug).unwrap().rev, 4);
    }

    #[test]
    fn the_hundredth_item_is_accepted_and_the_next_is_not() {
        let (_t, paths, slug) = fixture();
        for i in 0..MAX_ITEMS {
            add(&paths, &slug, &format!("p{i}")).unwrap();
        }
        assert_eq!(
            add(&paths, &slug, "one more").unwrap_err(),
            StoreError::QueueFull
        );
        let l = read_list(&paths, &slug).unwrap();
        assert_eq!(l.items.len(), 100);
        assert_eq!(l.rev, 100);
        // Done items still count toward the cap.
        let first = l.items[0].id.clone();
        apply(
            &paths,
            &slug,
            None,
            patch_op(&first, None, Some(true), None),
            5,
        )
        .unwrap();
        assert_eq!(
            add(&paths, &slug, "still full").unwrap_err(),
            StoreError::QueueFull
        );
        // Deleting one makes room again.
        apply(&paths, &slug, None, Op::Delete { id: first }, 6).unwrap();
        assert!(add(&paths, &slug, "room").is_ok());
    }

    #[test]
    fn the_sixty_fourth_project_is_accepted_and_the_next_is_not() {
        let (_t, paths, _s) = fixture();
        for i in 0..MAX_PROJECTS {
            let slug = SlateSlug::new(format!("p{i}")).unwrap();
            add(&paths, &slug, "x").unwrap();
        }
        let extra = SlateSlug::new("one-too-many").unwrap();
        assert_eq!(
            add(&paths, &extra, "x").unwrap_err(),
            StoreError::TooManyProjects
        );
        assert!(!paths.term_prompts_file(&extra).exists());
        // An existing project keeps working at the cap.
        let first = SlateSlug::new("p0").unwrap();
        assert!(add(&paths, &first, "y").is_ok());
    }

    #[test]
    fn emptying_a_ledger_removes_the_file_and_frees_a_slot_at_the_cap() {
        let (_t, paths, _s) = fixture();
        for i in 0..MAX_PROJECTS {
            let slug = SlateSlug::new(format!("p{i}")).unwrap();
            add(&paths, &slug, "x").unwrap();
        }
        let extra = SlateSlug::new("one-too-many").unwrap();
        assert_eq!(
            add(&paths, &extra, "x").unwrap_err(),
            StoreError::TooManyProjects
        );
        // Empty one project through its last item: the file goes away.
        let first = SlateSlug::new("p0").unwrap();
        let id = read_list(&paths, &first).unwrap().items[0].id.clone();
        let r = apply(&paths, &first, Some(1), Op::Delete { id }, 9).unwrap();
        assert!(r.changed);
        assert!(r.list.items.is_empty());
        assert_eq!(r.list.rev, 0, "an emptied project is back to no file");
        assert!(!paths.term_prompts_file(&first).exists());
        assert_eq!(read_list(&paths, &first).unwrap().rev, 0);
        // The freed slot admits a new project.
        assert!(add(&paths, &extra, "x").is_ok());
    }

    #[test]
    fn html_and_template_text_round_trips_verbatim_as_data() {
        let (_t, paths, slug) = fixture();
        let tag = "kb-prompt";
        let hostile = format!(
            "<img src=x onerror=alert(1)>\n<template id=\"{tag}\">x</template> & \"q\" </script>"
        );
        let hostile = hostile.as_str();
        let l = add(&paths, &slug, hostile).unwrap().list;
        assert_eq!(
            l.items[0].text, hostile,
            "stored and answered byte-for-byte"
        );
        let again = read_list(&paths, &slug).unwrap();
        assert_eq!(again.items[0].text, hostile);
    }

    #[test]
    fn bad_slugs_never_parse() {
        let too_long = "a".repeat(65);
        let longest = "a".repeat(64);
        for bad in [
            "../x",
            "A",
            too_long.as_str(),
            "a/b",
            "",
            "a.b",
            "a b",
            "%2e%2e",
        ] {
            assert!(parse_slug(bad).is_err(), "{bad:?} must be refused");
        }
        for good in ["a", "my-proj_1", longest.as_str()] {
            assert!(parse_slug(good).is_ok(), "{good:?} must parse");
        }
    }

    #[test]
    fn item_id_shape() {
        assert!(is_valid_item_id("q_0123456789ab"));
        for bad in [
            "q_0123456789AB",
            "q_0123456789a",
            "x_0123456789ab",
            "q_0123456789abc",
            "../etc",
        ] {
            assert!(!is_valid_item_id(bad), "{bad}");
        }
    }

    #[test]
    fn position_moves_and_clamps() {
        let (_t, paths, slug) = fixture();
        for t in ["a", "b", "c", "d"] {
            add(&paths, &slug, t).unwrap();
        }
        let l = read_list(&paths, &slug).unwrap();
        let texts = |l: &PromptList| l.items.iter().map(|i| i.text.clone()).collect::<Vec<_>>();
        let a = l.items[0].id.clone();
        // Move the first to index 2.
        let l = apply(&paths, &slug, Some(4), patch_op(&a, None, None, Some(2)), 9)
            .unwrap()
            .list;
        assert_eq!(texts(&l), ["b", "c", "a", "d"]);
        assert_eq!(l.rev, 5);
        assert_eq!(l.items[2].order, 2);
        // A huge position clamps to the last slot.
        let l = apply(
            &paths,
            &slug,
            Some(5),
            patch_op(&a, None, None, Some(9999)),
            9,
        )
        .unwrap()
        .list;
        assert_eq!(texts(&l), ["b", "c", "d", "a"]);
        // Position 0 moves it to the front.
        let l = apply(&paths, &slug, Some(6), patch_op(&a, None, None, Some(0)), 9)
            .unwrap()
            .list;
        assert_eq!(texts(&l), ["a", "b", "c", "d"]);
        // Moving to where it already is is a no-op: no rev bump, no write.
        let r = apply(&paths, &slug, Some(7), patch_op(&a, None, None, Some(0)), 9).unwrap();
        assert!(!r.changed);
        assert_eq!(r.list.rev, 7);
    }

    #[test]
    fn done_sets_and_clears_done_at_and_a_repeat_is_a_noop() {
        let (_t, paths, slug) = fixture();
        let l = add(&paths, &slug, "a").unwrap().list;
        let id = l.items[0].id.clone();
        assert_eq!(l.items[0].done_at, None);
        let l = apply(
            &paths,
            &slug,
            Some(1),
            patch_op(&id, None, Some(true), None),
            4242,
        )
        .unwrap()
        .list;
        assert_eq!(l.items[0].done_at, Some(4242));
        // Done again: nothing changes, `done_at` keeps its first stamp.
        let r = apply(
            &paths,
            &slug,
            Some(2),
            patch_op(&id, None, Some(true), None),
            9999,
        )
        .unwrap();
        assert!(!r.changed);
        assert_eq!(r.list.items[0].done_at, Some(4242));
        assert_eq!(r.list.rev, 2);
        let l = apply(
            &paths,
            &slug,
            Some(2),
            patch_op(&id, None, Some(false), None),
            5,
        )
        .unwrap()
        .list;
        assert_eq!(l.items[0].done_at, None);
        assert_eq!(l.rev, 3);
    }

    #[test]
    fn text_edit_validates_and_an_unchanged_text_is_a_noop() {
        let (_t, paths, slug) = fixture();
        let id = add(&paths, &slug, "old").unwrap().list.items[0].id.clone();
        let l = apply(
            &paths,
            &slug,
            Some(1),
            patch_op(&id, Some("  new "), None, None),
            2,
        )
        .unwrap()
        .list;
        assert_eq!(l.items[0].text, "new");
        assert_eq!(l.rev, 2);
        let r = apply(
            &paths,
            &slug,
            Some(2),
            patch_op(&id, Some("new"), None, None),
            3,
        )
        .unwrap();
        assert!(!r.changed);
        assert!(matches!(
            apply(
                &paths,
                &slug,
                Some(2),
                patch_op(&id, Some(" "), None, None),
                3
            ),
            Err(StoreError::BadText(_))
        ));
        assert_eq!(
            apply(
                &paths,
                &slug,
                Some(2),
                patch_op("q_000000000000", Some("z"), None, None),
                3
            )
            .unwrap_err(),
            StoreError::NotFound
        );
    }

    #[test]
    fn stale_revision_is_refused_and_the_file_is_byte_identical() {
        let (_t, paths, slug) = fixture();
        let id = add(&paths, &slug, "a").unwrap().list.items[0].id.clone();
        let file = paths.term_prompts_file(&slug);
        let before = std::fs::read(&file).unwrap();
        let err = apply(
            &paths,
            &slug,
            Some(0),
            patch_op(&id, None, Some(true), None),
            5,
        )
        .unwrap_err();
        assert_eq!(err, StoreError::Stale { current: 1 });
        let err = apply(&paths, &slug, Some(0), Op::Delete { id }, 5).unwrap_err();
        assert_eq!(err, StoreError::Stale { current: 1 });
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }

    #[test]
    fn debug_output_never_contains_the_text() {
        let item = PromptItem {
            id: "q_000000000000".into(),
            text: SENTINEL.into(),
            created_at: 1,
            done_at: None,
            order: 0,
            when_done: None,
        };
        let list = PromptList {
            project: "p".into(),
            rev: 1,
            items: vec![item.clone()],
        };
        let stored = StoredItem {
            id: "q_000000000000".into(),
            text: SENTINEL.into(),
            created_at: 1,
            done_at: None,
            when_done: None,
        };
        let doc = Doc {
            schema: SCHEMA.into(),
            project: "p".into(),
            rev: 1,
            items: vec![stored.clone()],
        };
        let add = PromptAdd {
            text: SENTINEL.into(),
            arm: None,
        };
        let patch = PromptPatch {
            text: Some(SENTINEL.into()),
            done: None,
            position: None,
            arm: None,
            disarm: None,
        };
        for dbg in [
            format!("{item:?}"),
            format!("{list:?}"),
            format!("{stored:?}"),
            format!("{doc:?}"),
            format!("{add:?}"),
            format!("{patch:?}"),
            format!(
                "{:#?}",
                Applied {
                    list,
                    changed: true
                }
            ),
        ] {
            assert!(!dbg.contains(SENTINEL), "Debug leaked the text: {dbg}");
        }
    }

    #[derive(Clone)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Write for Capture {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Capture {
        type Writer = Capture;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    #[test]
    fn tracing_output_never_contains_the_text() {
        let cap = Capture(Arc::new(Mutex::new(Vec::new())));
        let sub = tracing_subscriber::fmt()
            .with_writer(cap.clone())
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .finish();
        let _all = crate::test_log::ask_every_subscriber();
        tracing::subscriber::with_default(sub, || {
            let (_t, paths, slug) = fixture();
            tracing::info!("capture-marker");
            let l = add(&paths, &slug, SENTINEL).unwrap().list;
            let id = l.items[0].id.clone();
            apply(
                &paths,
                &slug,
                Some(1),
                patch_op(&id, Some(SENTINEL), Some(true), Some(0)),
                3,
            )
            .unwrap();
            let _ = apply(&paths, &slug, Some(99), Op::Delete { id: id.clone() }, 3);
            // A corrupt-ledger refusal logs too: it must not echo content.
            std::fs::write(
                paths.term_prompts_file(&slug),
                format!("{{\"schema\":\"{SENTINEL}\"}}"),
            )
            .unwrap();
            let _ = read_list(&paths, &slug);
            let _ = add(&paths, &slug, SENTINEL);
        });
        let logged = String::from_utf8_lossy(&cap.0.lock().unwrap()).into_owned();
        assert!(
            logged.contains("capture-marker"),
            "capture must work: {logged}"
        );
        assert!(
            logged.contains("term-prompts"),
            "the module logs, so the check is not vacuous: {logged}"
        );
        assert!(!logged.contains(SENTINEL), "text reached the log: {logged}");
    }

    #[test]
    fn if_match_parsing() {
        let h = |v: &str| {
            let mut m = HeaderMap::new();
            m.insert(header::IF_MATCH, HeaderValue::from_str(v).unwrap());
            m
        };
        assert!(matches!(parse_if_match(&HeaderMap::new()), IfMatch::Absent));
        assert!(matches!(parse_if_match(&h("\"7\"")), IfMatch::Rev(7)));
        assert!(matches!(parse_if_match(&h("7")), IfMatch::Rev(7)));
        assert!(matches!(parse_if_match(&h("W/\"7\"")), IfMatch::Rev(7)));
        assert!(matches!(parse_if_match(&h("*")), IfMatch::Malformed));
        assert!(matches!(parse_if_match(&h("\"x\"")), IfMatch::Malformed));
        assert!(matches!(parse_if_match(&h("\"-1\"")), IfMatch::Malformed));
    }

    #[test]
    fn event_payload_keys_match_the_declared_schema_keys() {
        let v = serde_json::to_value(TermPromptsEvent {
            project: "p".into(),
            rev: 3,
        })
        .unwrap();
        let mut got: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        got.sort();
        let mut want: Vec<String> = crate::routes::schema::TERM_PROMPTS_KEYS
            .iter()
            .map(|s| s.to_string())
            .collect();
        want.sort();
        assert_eq!(got, want);
    }
}
