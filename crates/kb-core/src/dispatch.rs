//! `kb-core::dispatch` — the `kb-dispatch/1` append-only dispatch ledger
//! (kbt2 DISP11, sessctl unit U1.1).
//!
//! A dispatch is one act one agent (or the operator) directs at a session:
//! start, send, answer, ask, stop, resume, reply, plus the operator's
//! approve/deny and the standing `rule`/`policy` changes. Every act is ONE
//! row in `<state>/dispatch/ledger.jsonl`; what happened to it afterwards is
//! more rows (`outcome`, `approve`, `deny`, `stop`) that point back with
//! `of`. The state of an act is NEVER stored: [`derive_state`] folds the rows
//! at read time, from the rows alone, with no clock.
//!
//! This module is pure data. It has no route, no CLI verb, no delivery
//! service: nothing in this release sends a byte to any session. It is the
//! record the later units write before they deliver, so that a failed write
//! means no delivery.
//!
//! Invariants (the #6 sidecar-ledger family, DISPATCH amendment):
//!
//! - ONE lock per [`DispatchLedger`] (callers share one `Arc`). `seq` is
//!   minted UNDER the lock and is the revision token; ids are `d-<seq>`.
//!   `seq` is dense, starts at 1 and continues across rotated generations.
//! - A rotation never changes what the operator decided or still has to
//!   decide. Readers look at the current generation only, so a new one begins
//!   with the rows that still have an effect (`carry_over`): the global pause,
//!   the hands-off sessions, the standing rules, the chains with a stopped
//!   session, and every act that waits for the operator or for its delivery.
//!   They are the same rows, with their own `id` and `seq`, so every reader
//!   understands them and the archives stay whole;
//!   [`DispatchLedger::read_all_generations`] returns each `seq` once.
//! - Append = `O_APPEND` one line + `sync_all`. A failed append returns
//!   `Err` and the caller must not deliver. A failure before any byte is
//!   written (create dir, rotate, open) keeps the seq; a failure of
//!   `write_all` or `sync_all` may have left a parseable row on disk, so its
//!   seq is BURNED (never minted again).
//! - Text is stored SCRUBBED (the secrets floor of
//!   [`crate::session_scrub`]) and capped at [`BODY_MAX_BYTES`]. The write
//!   API takes raw text and keeps only the scrubbed form, its sha256 and its
//!   length; raw text never reaches disk. The hash is over the scrubbed text,
//!   so a stored hash cannot confirm a guess at the secret that was removed.
//!   Every other caller-supplied free string (`reason`, `answers.tool`,
//!   `from.id`/`harness`, `to.*`, `rule_id`, `parent`, `root`, `of`) is
//!   scrubbed the same way and capped at [`FIELD_MAX_BYTES`] (refused, never
//!   truncated).
//! - Rows are surfaced, never scored: no ranking module reads this module
//!   (see the `no_ranking_module_reads_dispatch` test below).
//! - Not indexed, mutated only through the ledger API, registered in
//!   `KbPaths::state_members` (daemon-wide, persistent) so backup and
//!   restore carry it.
//!
//! A torn final line (a crash mid-append) is skipped by readers: a line
//! counts as a row only when it parses. Its `seq` is never reused when it
//! can be read back from the fragment.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::paths::KbPaths;
use crate::session_scrub::{scrub_transcript, ScrubOptions};
use crate::{Error, Result};

/// Wire schema string of the ledger (documents the file; rows carry none).
pub const SCHEMA: &str = "kb-dispatch/1";

/// Deepest allowed dispatch chain (a root start is depth 0). Not enforced
/// here: the delivery service that writes rows enforces it.
pub const MAX_DEPTH: u8 = 3;
/// Concurrent children one root chain may have open. Not enforced here.
pub const MAX_CHILDREN_PER_ROOT: usize = 3;
/// Dispatches one sender may make per minute. Not enforced here.
pub const RATE_PER_MIN_PER_SENDER: u32 = 6;
/// Seconds within which an identical dispatch from the same sender to the
/// same target counts as a duplicate. Not enforced here.
pub const DUPLICATE_WINDOW_SECS: i64 = 60;
/// Seconds a `pending-operator` act waits for a tap before an `expired`
/// outcome row is written. Not enforced here; derivation never reads time.
pub const PENDING_EXPIRY_SECS: i64 = 300;
/// Seconds a `queued` act may wait for its delivery point before an
/// `expired` outcome row is written. Not enforced here.
pub const QUEUE_TTL_SECS: i64 = 900;
/// Cap, in bytes, on every short caller-supplied free string (`reason`,
/// `answers.tool`, ids, harness names, `rule_id`, ...). Over-cap is refused
/// with `field-too-long`, never truncated.
pub const FIELD_MAX_BYTES: usize = 256;
/// Cap, in bytes, on a stored body or on raw text offered to the ledger.
/// Over-cap raw text is refused, never truncated.
pub const BODY_MAX_BYTES: usize = 32 * 1024;
/// Longest lifetime a standing rule may be created with. The rule route
/// enforces it; a rotation relies on it to drop the rules that have ended.
pub const RULE_MAX_TTL_SECS: i64 = 86_400;
/// Agent-launched terminals may use at most `max_terms / AGENT_TERMS_DIVISOR`.
/// Not enforced here.
pub const AGENT_TERMS_DIVISOR: usize = 2;
/// When the current ledger file has grown by this many bytes since its
/// generation began, the next append first archives it as
/// `ledger.<gen>.jsonl` and starts a new generation.
pub const LEDGER_ROTATE_BYTES: u64 = 8 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Vocabulary
// ---------------------------------------------------------------------------

/// What a row is. Unknown kinds written by a newer binary read back as
/// [`Kind::Unknown`] and are ignored by derivation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Start,
    Send,
    Answer,
    Ask,
    Stop,
    Resume,
    Reply,
    Approve,
    Deny,
    Rule,
    Policy,
    Outcome,
    /// DISP33: stop the target's current turn, then deliver a message. Never
    /// `consent: free`: [`DispatchLedger::append`] refuses that.
    Interrupt,
    #[serde(other)]
    Unknown,
}

/// Who an act came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FromKind {
    Operator,
    Session,
    /// A kind this binary does not know (a row from a newer binary). The row
    /// is kept; derivation never lets it approve anything.
    #[serde(other)]
    Unknown,
}

/// How far the `from` label can be trusted. There is never a "verified".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    /// The operator's own SPA gesture.
    Operator,
    /// A caller-supplied identity, cross-checked at best, never proven.
    Claimed,
    /// A strength this binary does not know (a row from a newer binary).
    /// Treated as [`Strength::Claimed`] everywhere ([`Strength::effective`]).
    #[serde(other)]
    Unknown,
}

impl Strength {
    /// The value to act on: an unknown strength is `Claimed` (restrictive).
    pub fn effective(self) -> Strength {
        match self {
            Strength::Unknown => Strength::Claimed,
            s => s,
        }
    }
}

/// The actor of a row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    pub kind: FromKind,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub harness: String,
    pub strength: Strength,
}

/// The target of a row. `cwd_basename` is a basename, never a path.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term_id: Option<String>,
    #[serde(default)]
    pub harness: String,
    #[serde(default)]
    pub cwd_basename: String,
}

/// A stored text: scrubbed, with the hash and length of the SCRUBBED text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Body {
    pub scrubbed: String,
    pub sha256: String,
    pub len: usize,
}

/// A permission/question answer's subject: which tool, with which
/// (scrubbed) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answers {
    pub tool: String,
    pub args_scrubbed: String,
    pub args_sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
}

/// Whether an act needs the operator before it may be delivered. The
/// initial state of an act row. The default is the RESTRICTIVE value: a row
/// that carries no `consent` (an old or foreign line) waits for the
/// operator rather than being treated as free.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Consent {
    /// Free within caps: derivation starts at `queued`.
    Free,
    /// One operator tap: derivation starts at `pending-operator`.
    #[default]
    Operator,
    /// A consent this binary does not know (a row from a newer binary).
    /// Treated as [`Consent::Operator`] everywhere ([`Consent::effective`]).
    #[serde(other)]
    Unknown,
}

impl Consent {
    /// The value to act on: an unknown consent is `Operator` (restrictive).
    pub fn effective(self) -> Consent {
        match self {
            Consent::Unknown => Consent::Operator,
            c => c,
        }
    }
}

impl crate::posture::Posture for Consent {
    fn restrictive() -> Self {
        Consent::Operator
    }
}

/// The state an `outcome` row reports. `Refused` carries its reason in the
/// row's `reason`; `Seen` may carry `reason: "unconfirmed"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeState {
    Queued,
    Delivered,
    Seen,
    Replied,
    Refused,
    Expired,
    Cancelled,
    Ended,
    #[serde(other)]
    Unknown,
}

/// One ledger line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub seq: u64,
    pub id: String,
    /// Unix seconds, supplied by the caller (this module reads no clock).
    pub at: i64,
    pub kind: Kind,
    pub from: Actor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default)]
    pub depth: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Body>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Answers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    /// The row id this row acts on (approve, deny, stop, outcome).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    /// For an `outcome` row: the state it reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<OutcomeState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub consent: Consent,
}

impl Row {
    /// This row without its stored words: all that links it to other rows.
    fn links(&self) -> Row {
        Row {
            seq: self.seq,
            id: self.id.clone(),
            at: self.at,
            kind: self.kind,
            from: self.from.clone(),
            to: self.to.clone(),
            parent: self.parent.clone(),
            depth: self.depth,
            root: self.root.clone(),
            body: None,
            answers: None,
            rule_id: self.rule_id.clone(),
            of: self.of.clone(),
            state: self.state,
            reason: self.reason.clone(),
            consent: self.consent,
        }
    }
}

// ---------------------------------------------------------------------------
// Write API
// ---------------------------------------------------------------------------

/// The arguments of an `answer` row, as raw text.
#[derive(Debug, Clone, Copy)]
pub struct NewAnswers<'a> {
    pub tool: &'a str,
    pub args_raw: &'a str,
    pub question: Option<&'a str>,
}

/// What a caller offers the ledger. Raw text goes in; only the scrubbed
/// form, its hash and its length are stored.
#[derive(Debug, Clone)]
pub struct NewRow<'a> {
    pub at: i64,
    pub kind: Kind,
    pub from: Actor,
    pub to: Option<Target>,
    pub parent: Option<String>,
    pub depth: u8,
    pub root: Option<String>,
    pub body_raw: Option<&'a str>,
    pub answers: Option<NewAnswers<'a>>,
    pub rule_id: Option<String>,
    pub of: Option<String>,
    pub state: Option<OutcomeState>,
    pub reason: Option<String>,
    pub consent: Consent,
}

impl<'a> NewRow<'a> {
    /// A bare row of `kind` from `from`; set the rest by field.
    pub fn new(at: i64, kind: Kind, from: Actor) -> Self {
        Self {
            at,
            kind,
            from,
            to: None,
            parent: None,
            depth: 0,
            root: None,
            body_raw: None,
            answers: None,
            rule_id: None,
            of: None,
            state: None,
            reason: None,
            consent: Consent::default(),
        }
    }
}

fn sha_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

/// Scrub `raw` with the secrets floor. The result may be longer or shorter
/// than `raw`; the cap applies to the raw offer AND the stored form.
fn scrub_text(raw: &str) -> Result<String> {
    if raw.len() > BODY_MAX_BYTES {
        return Err(Error::BadRequest("body-too-large".into()));
    }
    let (clean, _) = scrub_transcript(raw, &ScrubOptions::secrets_only());
    if clean.len() > BODY_MAX_BYTES {
        return Err(Error::BadRequest("body-too-large".into()));
    }
    Ok(clean)
}

/// Scrub one short free string with the secrets floor and enforce
/// [`FIELD_MAX_BYTES`] on the raw offer AND the stored form.
fn field(raw: &str) -> Result<String> {
    if raw.len() > FIELD_MAX_BYTES {
        return Err(Error::BadRequest("field-too-long".into()));
    }
    let (clean, _) = scrub_transcript(raw, &ScrubOptions::secrets_only());
    if clean.len() > FIELD_MAX_BYTES {
        return Err(Error::BadRequest("field-too-long".into()));
    }
    Ok(clean)
}

fn opt_field(raw: Option<String>) -> Result<Option<String>> {
    raw.as_deref().map(field).transpose()
}

fn make_body(raw: &str) -> Result<Body> {
    let scrubbed = scrub_text(raw)?;
    Ok(Body {
        sha256: sha_hex(&scrubbed),
        len: scrubbed.len(),
        scrubbed,
    })
}

// ---------------------------------------------------------------------------
// The ledger
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Inner {
    /// The seq the next append mints.
    next_seq: u64,
    /// The generation the CURRENT file belongs to (archives are older).
    generation: u32,
    /// False after a failed write, or when the file ended without a newline
    /// at open: the next append writes a separating newline first.
    tail_clean: bool,
    /// Bytes the current generation began with (0 when unknown, after an
    /// open). Rotation counts growth from here, so rows that are carried over
    /// can never make every append rotate.
    carried: u64,
}

/// The `kb-dispatch/1` ledger of one daemon. Blocking API: async callers go
/// through `spawn_blocking`. Callers share one instance (`Arc`) so there is
/// exactly one lock.
#[derive(Debug)]
pub struct DispatchLedger {
    paths: KbPaths,
    rotate_bytes: u64,
    inner: Mutex<Inner>,
    /// Test seam: a one-shot injected failure of the next append's write.
    #[cfg(test)]
    inject: Mutex<Option<FailAt>>,
}

/// Where the test seam fails the next append.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailAt {
    /// Half the line lands, then `write_all` errors.
    Write,
    /// The whole line lands, then `sync_all` errors.
    Sync,
}

/// The `<gen>` of `ledger.<gen>.jsonl`, or `None` for any other name.
fn archive_generation(name: &str) -> Option<u32> {
    let mid = name.strip_prefix("ledger.")?.strip_suffix(".jsonl")?;
    if mid.is_empty() || !mid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    mid.parse().ok()
}

/// Parse every line that is a row; skip the rest (a torn tail, a line
/// written by something else). Also returns the largest `seq` seen in any
/// line, parseable or not, so a fragment's seq is never minted again.
fn parse_lines(text: &str) -> (Vec<Row>, u64) {
    let mut rows = Vec::new();
    let mut hint = 0u64;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Row>(line) {
            Ok(row) => {
                hint = hint.max(row.seq);
                rows.push(row);
            }
            Err(_) => hint = hint.max(seq_hint(line)),
        }
    }
    (rows, hint)
}

/// The `"seq":N` a torn fragment starts with, or 0.
fn seq_hint(line: &str) -> u64 {
    let Some(rest) = line.trim_start().strip_prefix("{\"seq\":") else {
        return 0;
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().unwrap_or(0)
}

/// One stored line, newline included.
fn encode(row: &Row) -> Result<String> {
    let mut line = serde_json::to_string(row)
        .map_err(|e| Error::BadRequest(format!("dispatch-row-encode: {e}")))?;
    line.push('\n');
    Ok(line)
}

/// Put `bytes` at `path` in one step. The bytes are on disk BEFORE the rename
/// (`fsx::write_atomic` does not wait for that): a crash must not leave an
/// empty ledger where the operator's pause was. The ledger's lock makes the
/// fixed temporary name safe.
fn place(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("jsonl.tmp");
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(crate::fsx::PRIVATE_FILE_MODE)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)?;
    let dir = path.parent().unwrap_or(path);
    if let Err(e) = File::open(dir).and_then(|d| d.sync_all()) {
        tracing::debug!(error = %e, "dispatch dir fsync after a rotation failed");
    }
    Ok(())
}

/// The kinds that are acts: they wait, are delivered or end.
fn is_act(k: Kind) -> bool {
    matches!(
        k,
        Kind::Start
            | Kind::Send
            | Kind::Answer
            | Kind::Ask
            | Kind::Stop
            | Kind::Resume
            | Kind::Reply
            | Kind::Interrupt
    )
}

/// The rows of an ended generation that the next one begins with, in `seq`
/// order: the ones an operator's decision still rests on. PURE; `now` is the
/// `at` of the row being appended.
///
/// - the newest `pause` unless it was lifted, and the newest `hands-off` of
///   every session that is still hands-off;
/// - every rule create younger than [`RULE_MAX_TTL_SECS`] (an older one has
///   expired) with the rows that revoke it, so a revoked rule stays revoked;
/// - every act that derives `pending-operator` or `queued`, with what acted on
///   it. These come whole: the card shows the stored (scrubbed) text, the
///   release compares it with the raw text the daemon holds in memory, and the
///   duplicate check reads its hash. The act it points at (`parent`, `of`)
///   comes too, or a pending stop would have nothing to stop;
/// - for a session a `stop` still closes, or one an unsettled act names, its
///   whole chain: every bound `start` that shares a session with it, what
///   acted on those starts, and the lifts of its sessions.
///   [`stopped_sessions`] reads nothing else, so it answers the same over
///   these rows as over the old ones. The words of a chain row are left in the
///   archive: only its links matter, and rows that are copied at each rotation
///   have to stay small. A `reply` that was delivered moves no stop and is
///   left out for the same reason.
fn carry_over(rows: &[Row], now: i64) -> Vec<Row> {
    let mut rows: Vec<&Row> = rows.iter().collect();
    rows.sort_by_key(|r| r.seq);
    let session = |r: &Row| r.to.as_ref().and_then(|t| t.session_id.clone());
    let mut keep: HashSet<u64> = HashSet::new();

    let mut pause = None;
    let mut hands_off: HashMap<String, u64> = HashMap::new();
    for r in rows.iter().filter(|r| r.kind == Kind::Policy) {
        match (r.reason.as_deref(), session(r)) {
            (Some("pause"), _) => pause = Some(r.seq),
            (Some("unpause"), _) => pause = None,
            (Some("hands-off"), Some(sid)) => {
                hands_off.insert(sid, r.seq);
            }
            (Some("hands-on"), Some(sid)) => {
                hands_off.remove(&sid);
            }
            _ => {}
        }
    }
    keep.extend(pause);
    keep.extend(hands_off.into_values());

    let mut rules: HashSet<&str> = HashSet::new();
    for r in rows.iter().filter(|r| r.kind == Kind::Rule) {
        let live = match r.of.as_deref() {
            None => now.saturating_sub(r.at) < RULE_MAX_TTL_SECS && rules.insert(&r.id),
            Some(of) => rules.contains(of),
        };
        if live {
            keep.insert(r.seq);
        }
    }

    let owned: Vec<Row> = rows.iter().map(|r| r.links()).collect();
    let mut chain = stopped_sessions(&owned);

    // A reply moves only an act that was delivered, so it never decides
    // whether one is unsettled. Each act is folded over its own rows alone.
    let mut acting: HashMap<&str, Vec<&Row>> = HashMap::new();
    for r in owned.iter().filter(|r| r.kind != Kind::Reply) {
        if let Some(of) = r.of.as_deref() {
            acting.entry(of).or_default().push(r);
        }
    }
    let mut subjects: HashSet<&str> = HashSet::new();
    for act in owned.iter().filter(|r| is_act(r.kind)) {
        let on: &[&Row] = acting.get(act.id.as_str()).map_or(&[], Vec::as_slice);
        let own: Vec<Row> = std::iter::once(act)
            .chain(on.iter().copied())
            .cloned()
            .collect();
        if !matches!(
            derive_state(act.seq, &own),
            Some(DerivedState::PendingOperator | DerivedState::Queued)
        ) {
            continue;
        }
        keep.insert(act.seq);
        keep.extend(on.iter().map(|r| r.seq));
        subjects.extend(act.parent.as_deref());
        subjects.extend(act.of.as_deref());
        chain.extend(session(act));
        if act.from.kind == FromKind::Session {
            chain.insert(act.from.id.clone());
        }
    }

    let starts: Vec<(&Row, String)> = owned
        .iter()
        .filter(|r| r.kind == Kind::Start)
        .filter_map(|r| Some((r, bound_child(&owned, &r.id)?)))
        .collect();
    for (start, child) in &starts {
        if subjects.contains(start.id.as_str()) {
            chain.insert(child.clone());
        }
    }
    loop {
        let before = chain.len();
        for (start, child) in &starts {
            let parent = (start.from.kind == FromKind::Session).then_some(&start.from.id);
            if chain.contains(child) || parent.is_some_and(|p| chain.contains(p)) {
                chain.insert(child.clone());
                chain.extend(parent.cloned());
            }
        }
        if chain.len() == before {
            break;
        }
    }
    let mut acts: HashSet<&str> = starts
        .iter()
        .filter(|(_, child)| chain.contains(child))
        .map(|(start, _)| start.id.as_str())
        .chain(subjects)
        .collect();
    let mut linked: HashSet<u64> = HashSet::new();
    for r in &owned {
        let lift = matches!(r.reason.as_deref(), Some(STOP_LIFTED | STOP_LIFT_UNDONE));
        let part = acts.contains(r.id.as_str())
            || match r.kind {
                Kind::Policy => lift && session(r).is_some_and(|s| chain.contains(&s)),
                Kind::Approve | Kind::Deny | Kind::Stop | Kind::Outcome => {
                    r.of.as_deref().is_some_and(|of| acts.contains(of))
                }
                _ => false,
            };
        if part {
            linked.insert(r.seq);
            // What acted on a stop closes that stop: it comes along too.
            if r.kind == Kind::Stop {
                acts.insert(&r.id);
            }
        }
    }

    rows.into_iter()
        .zip(&owned)
        .filter_map(|(whole, links)| {
            if keep.contains(&whole.seq) {
                Some(whole.clone())
            } else {
                linked.contains(&whole.seq).then(|| links.clone())
            }
        })
        .collect()
}

fn read_text(path: &std::path::Path) -> Result<String> {
    match File::open(path) {
        Ok(mut f) => {
            let mut bytes = Vec::new();
            f.read_to_end(&mut bytes)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.into()),
    }
}

impl DispatchLedger {
    /// Open the ledger at the daemon's state dir with the production
    /// rotation threshold. Creates nothing until the first append.
    pub fn open(paths: &KbPaths) -> Result<Self> {
        Self::open_with(paths, LEDGER_ROTATE_BYTES)
    }

    /// [`open`](Self::open) with the rotation threshold as a parameter (so
    /// rotation is testable without writing megabytes).
    pub fn open_with(paths: &KbPaths, rotate_bytes: u64) -> Result<Self> {
        let current_path = paths.dispatch_ledger_file();
        let current = read_text(&current_path)?;
        let (_, cur_hint) = parse_lines(&current);

        let mut newest_archive = 0u32;
        if let Ok(rd) = std::fs::read_dir(paths.dispatch_dir()) {
            for ent in rd.flatten() {
                if let Some(g) = ent.file_name().to_str().and_then(archive_generation) {
                    newest_archive = newest_archive.max(g);
                }
            }
        }
        // The head: the current file's or the newest archive's, whichever is
        // later. After a crash between a rotation and its append the current
        // file holds only carried rows, whose seqs are all older.
        let mut head = cur_hint;
        if newest_archive > 0 {
            let text = read_text(&paths.dispatch_archive_file(newest_archive))?;
            head = head.max(parse_lines(&text).1);
        }
        Ok(Self {
            paths: paths.clone(),
            rotate_bytes,
            inner: Mutex::new(Inner {
                next_seq: head + 1,
                generation: newest_archive + 1,
                tail_clean: current.is_empty() || current.ends_with('\n'),
                carried: 0,
            }),
            #[cfg(test)]
            inject: Mutex::new(None),
        })
    }

    /// Append one act. Validates and scrubs `new`, mints `seq` under the
    /// lock, writes one line and fsyncs. Returns the stored row (scrubbed).
    /// On `Err` the caller must not deliver. A seq whose bytes may have
    /// landed (`write_all`/`sync_all` failed) is burned, never reused.
    pub fn append(&self, new: NewRow<'_>) -> Result<Row> {
        // Everything fallible and lock-free first.
        if let Some(to) = &new.to {
            if to.cwd_basename.contains('/') {
                return Err(Error::BadRequest("cwd-basename-has-slash".into()));
            }
        }
        // DISP33: an interrupt needs the operator's tap EVERY time. A free
        // interrupt row is refused here, whatever the caller.
        if new.kind == Kind::Interrupt && new.consent != Consent::Operator {
            return Err(Error::BadRequest("interrupt-never-free".into()));
        }
        // A leading `/` (2026-12-13) and a leading `@` (2026-12-14) are both
        // allowed by operator ruling: delegated text may start with either.
        // The routes own the single-line rule for `/`; the body cap, control
        // characters and empty text stay refused for every shape.
        let from = Actor {
            kind: new.from.kind,
            id: field(&new.from.id)?,
            harness: field(&new.from.harness)?,
            strength: new.from.strength,
        };
        let to = new
            .to
            .map(|t| -> Result<Target> {
                let cwd_basename = field(&t.cwd_basename)?;
                if cwd_basename.contains('/') {
                    return Err(Error::BadRequest("cwd-basename-has-slash".into()));
                }
                Ok(Target {
                    session_id: opt_field(t.session_id)?,
                    term_id: opt_field(t.term_id)?,
                    harness: field(&t.harness)?,
                    cwd_basename,
                })
            })
            .transpose()?;
        let parent = opt_field(new.parent)?;
        let root = opt_field(new.root)?;
        let rule_id = opt_field(new.rule_id)?;
        let of = opt_field(new.of)?;
        let reason = opt_field(new.reason)?;
        let body = new.body_raw.map(make_body).transpose()?;
        let answers = new
            .answers
            .map(|a| -> Result<Answers> {
                let tool = field(a.tool)?;
                let args = scrub_text(a.args_raw)?;
                let question = a.question.map(scrub_text).transpose()?;
                Ok(Answers {
                    tool,
                    args_sha: sha_hex(&args),
                    args_scrubbed: args,
                    question,
                })
            })
            .transpose()?;

        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let seq = inner.next_seq;
        let row = Row {
            seq,
            id: format!("d-{seq}"),
            at: new.at,
            kind: new.kind,
            from,
            to,
            parent,
            depth: new.depth,
            root,
            body,
            answers,
            rule_id,
            of,
            state: new.state,
            reason,
            consent: new.consent,
        };
        let line = encode(&row)?;

        std::fs::create_dir_all(self.paths.dispatch_dir())?;
        let cur = self.paths.dispatch_ledger_file();
        // Rotate before writing, never after: the new row follows the carried
        // rows as the first new line of the new generation.
        if let Ok(meta) = std::fs::metadata(&cur) {
            let grown = meta.len().saturating_sub(inner.carried);
            if grown > 0 && grown >= self.rotate_bytes {
                let carried = self.rotate(&cur, inner.generation, row.at)?;
                inner.carried = carried;
                inner.generation += 1;
                inner.tail_clean = true;
            }
        }
        // Opening is the last step before any byte can land: a failure here
        // wrote nothing, so the seq stays available.
        let opened = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(crate::fsx::PRIVATE_FILE_MODE)
            .open(&cur);
        let mut f = match opened {
            Ok(f) => f,
            Err(e) => {
                inner.tail_clean = false;
                return Err(e.into());
            }
        };
        #[cfg(test)]
        let inject = self.inject.lock().unwrap_or_else(|p| p.into_inner()).take();
        let write = (|| -> std::io::Result<()> {
            if !inner.tail_clean {
                f.write_all(b"\n")?;
            }
            #[cfg(test)]
            if inject == Some(FailAt::Write) {
                f.write_all(&line.as_bytes()[..line.len() / 2])?;
                return Err(std::io::Error::other("injected write failure"));
            }
            f.write_all(line.as_bytes())?;
            #[cfg(test)]
            if inject == Some(FailAt::Sync) {
                return Err(std::io::Error::other("injected sync failure"));
            }
            f.sync_all()
        })();
        match write {
            Ok(()) => {
                inner.tail_clean = true;
                inner.next_seq = seq + 1;
                Ok(row)
            }
            Err(e) => {
                // Bytes may have landed, and a landed line parses as a row:
                // BURN the seq so it is never minted again, and separate the
                // possible fragment from the next row.
                inner.tail_clean = false;
                inner.next_seq = seq + 1;
                Err(e.into())
            }
        }
    }

    /// End the current generation: archive `cur` byte for byte, then replace
    /// it with the rows of [`carry_over`]. `cur` is never missing on the way,
    /// so a concurrent or a later reader finds the old generation or the new
    /// one, never one without the operator's policy. Returns the size of the
    /// new file.
    fn rotate(&self, cur: &std::path::Path, generation: u32, now: i64) -> Result<u64> {
        let old = std::fs::read(cur)?;
        let rows = parse_lines(&String::from_utf8_lossy(&old)).0;
        let mut begin = String::new();
        for row in carry_over(&rows, now) {
            begin.push_str(&encode(&row)?);
        }
        place(&self.paths.dispatch_archive_file(generation), &old)?;
        place(cur, begin.as_bytes())?;
        Ok(begin.len() as u64)
    }

    /// Every readable row of the CURRENT generation, in file order (which is
    /// `seq` order): the rows carried over from the last one, then its own.
    pub fn read_rows(&self) -> Result<Vec<Row>> {
        Ok(parse_lines(&read_text(&self.paths.dispatch_ledger_file())?).0)
    }

    /// Every readable row of every generation, oldest first. A row that was
    /// carried over is returned once, as its first generation stored it. For
    /// backup tests and audits; routine readers use
    /// [`read_rows`](Self::read_rows).
    pub fn read_all_generations(&self) -> Result<Vec<Row>> {
        let mut gens: Vec<u32> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(self.paths.dispatch_dir()) {
            for ent in rd.flatten() {
                if let Some(g) = ent.file_name().to_str().and_then(archive_generation) {
                    gens.push(g);
                }
            }
        }
        gens.sort_unstable();
        let mut out = Vec::new();
        for g in gens {
            out.extend(parse_lines(&read_text(&self.paths.dispatch_archive_file(g))?).0);
        }
        out.extend(self.read_rows()?);
        let mut seen = HashSet::new();
        out.retain(|r| seen.insert(r.seq));
        Ok(out)
    }

    /// The path of the current ledger file.
    pub fn ledger_path(&self) -> PathBuf {
        self.paths.dispatch_ledger_file()
    }
}

// ---------------------------------------------------------------------------
// State derivation
// ---------------------------------------------------------------------------

/// The derived state of an act. Never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DerivedState {
    PendingOperator,
    Queued,
    Delivered,
    Seen,
    Replied,
    Refused(String),
    Expired,
    Cancelled,
    Ended,
}

impl DerivedState {
    /// `pending-operator|queued|delivered|seen|replied|refused:<reason>|
    /// expired|cancelled|ended`.
    pub fn as_wire(&self) -> String {
        match self {
            DerivedState::PendingOperator => "pending-operator".into(),
            DerivedState::Queued => "queued".into(),
            DerivedState::Delivered => "delivered".into(),
            DerivedState::Seen => "seen".into(),
            DerivedState::Replied => "replied".into(),
            DerivedState::Refused(r) => format!("refused:{r}"),
            DerivedState::Expired => "expired".into(),
            DerivedState::Cancelled => "cancelled".into(),
            DerivedState::Ended => "ended".into(),
        }
    }

    /// Terminal states never change again.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            DerivedState::Refused(_)
                | DerivedState::Expired
                | DerivedState::Cancelled
                | DerivedState::Ended
        )
    }

    /// Position on the forward-only line; terminal states have none.
    fn rank(&self) -> Option<u8> {
        match self {
            DerivedState::PendingOperator => Some(0),
            DerivedState::Queued => Some(1),
            DerivedState::Delivered => Some(2),
            DerivedState::Seen => Some(3),
            DerivedState::Replied => Some(4),
            _ => None,
        }
    }
}

impl Serialize for DerivedState {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.as_wire())
    }
}

/// Fold the rows that act on `row_seq`'s row into its state. PURE: the
/// answer depends on `rows` alone (no clock, no IO); rows are applied in
/// `seq` order whatever order they are passed in. `None` when no row has
/// `row_seq`.
///
/// Rules:
/// - initial `pending-operator` when the row has `consent: operator` (or a
///   consent this binary does not know), else `queued`;
/// - `approve` moves `pending-operator` to `queued`; `deny` refuses an act
///   that has not been delivered (`refused:denied`); `stop` cancels one that
///   has not been delivered;
/// - an `outcome` row moves the state to the state it names: positive states
///   (`queued`..`replied`) only forward and never out of `pending-operator`
///   (only an `approve` row leaves it; see [`consent_bypass`]), `refused`/`expired`/`cancelled`
///   only before delivery, `ended` from anywhere except `replied`;
/// - terminal states and `replied` are sticky: a later row never changes
///   them;
/// - a `reply` row whose `of` is the act moves a `delivered` or `seen` act to
///   `replied`, provided the reply is itself live (derived `queued`,
///   `delivered`, `seen` or `replied`); a pending, refused, expired or
///   cancelled reply changes nothing;
/// - expiry exists only as an `outcome` row; unknown kinds and unknown
///   outcome states are ignored.
pub fn derive_state(row_seq: u64, rows: &[Row]) -> Option<DerivedState> {
    fold(row_seq, rows).map(|(state, _)| state)
}

/// True when a positive `outcome` row (queued, delivered, seen or replied)
/// tried to move `row_seq`'s act out of `pending-operator` while the act needs the
/// operator and no `approve` row came before it. [`derive_state`] ignores
/// such a row; this names the anomaly for display. A label, never an input
/// to [`derive_state`].
pub fn consent_bypass(row_seq: u64, rows: &[Row]) -> bool {
    fold(row_seq, rows).is_some_and(|(_, bypass)| bypass)
}

/// The one fold behind [`derive_state`] and [`consent_bypass`]: the derived
/// state and whether a consent bypass was seen on the way.
fn fold(row_seq: u64, rows: &[Row]) -> Option<(DerivedState, bool)> {
    let target = rows.iter().find(|r| r.seq == row_seq)?;
    // An interrupt is never free (DISP33): even a hand-edited `free` row
    // waits for the operator's tap.
    let mut state = match target.consent.effective() {
        Consent::Free if target.kind != Kind::Interrupt => DerivedState::Queued,
        _ => DerivedState::PendingOperator,
    };
    let mut bypass = false;
    let mut acting: Vec<&Row> = rows
        .iter()
        .filter(|r| r.seq > row_seq && r.of.as_deref() == Some(target.id.as_str()))
        .collect();
    acting.sort_by_key(|r| r.seq);
    for r in acting {
        if state.is_terminal() || state == DerivedState::Replied {
            break;
        }
        let rank = state.rank().unwrap_or(0);
        let undelivered = rank < 2;
        match r.kind {
            Kind::Approve => {
                // An approval from an actor this binary cannot interpret is
                // not an approval.
                if state == DerivedState::PendingOperator && r.from.kind != FromKind::Unknown {
                    state = DerivedState::Queued;
                }
            }
            Kind::Deny => {
                if undelivered {
                    state = DerivedState::Refused("denied".into());
                }
            }
            Kind::Stop => {
                if undelivered {
                    state = DerivedState::Cancelled;
                }
            }
            Kind::Reply => {
                // A reply to this act counts once the act is delivered, and
                // only while the reply is itself live: a reply still waiting
                // for the operator, or one that was refused, expired or
                // cancelled, never flips the act it answers.
                let live = matches!(
                    fold(r.seq, rows),
                    Some((
                        DerivedState::Queued
                            | DerivedState::Delivered
                            | DerivedState::Seen
                            | DerivedState::Replied,
                        _
                    ))
                );
                if live && matches!(state, DerivedState::Delivered | DerivedState::Seen) {
                    state = DerivedState::Replied;
                }
            }
            Kind::Outcome => {
                let Some(o) = r.state else { continue };
                match o {
                    OutcomeState::Queued
                    | OutcomeState::Delivered
                    | OutcomeState::Seen
                    | OutcomeState::Replied => {
                        // Only an approve row (or a free act) leaves
                        // `pending-operator`: an outcome row never does.
                        if state == DerivedState::PendingOperator {
                            bypass = true;
                            continue;
                        }
                        let next = match o {
                            OutcomeState::Queued => DerivedState::Queued,
                            OutcomeState::Delivered => DerivedState::Delivered,
                            OutcomeState::Seen => DerivedState::Seen,
                            _ => DerivedState::Replied,
                        };
                        if next.rank() > state.rank() {
                            state = next;
                        }
                    }
                    OutcomeState::Refused => {
                        if undelivered {
                            let why = r.reason.clone().unwrap_or_else(|| "unspecified".into());
                            state = DerivedState::Refused(why);
                        }
                    }
                    OutcomeState::Expired => {
                        if undelivered {
                            state = DerivedState::Expired;
                        }
                    }
                    OutcomeState::Cancelled => {
                        if undelivered {
                            state = DerivedState::Cancelled;
                        }
                    }
                    OutcomeState::Ended => state = DerivedState::Ended,
                    OutcomeState::Unknown => {}
                }
            }
            _ => {}
        }
    }
    Some((state, bypass))
}

/// True when `row_seq`'s row is `seen` only on the strength of an outcome
/// row flagged `unconfirmed` (no marker confirmed the delivery). A label for
/// display, never an input to [`derive_state`].
pub fn seen_is_unconfirmed(row_seq: u64, rows: &[Row]) -> bool {
    if derive_state(row_seq, rows) != Some(DerivedState::Seen) {
        return false;
    }
    let Some(target) = rows.iter().find(|r| r.seq == row_seq) else {
        return false;
    };
    rows.iter()
        .filter(|r| r.seq > row_seq && r.of.as_deref() == Some(target.id.as_str()))
        .filter(|r| r.kind == Kind::Outcome && r.state == Some(OutcomeState::Seen))
        .any(|r| r.reason.as_deref() == Some("unconfirmed"))
}

// ---------------------------------------------------------------------------
// Chains (pure, read time, never stored)
// ---------------------------------------------------------------------------

/// The session a `start` act bound: the newest `delivered` outcome row of
/// `start_id` that names a session. `None` while the start is unbound.
pub fn bound_child(rows: &[Row], start_id: &str) -> Option<String> {
    rows.iter()
        .filter(|o| {
            o.kind == Kind::Outcome
                && o.state == Some(OutcomeState::Delivered)
                && o.of.as_deref() == Some(start_id)
        })
        .filter_map(|o| o.to.as_ref().and_then(|t| t.session_id.clone()))
        .next_back()
}

/// Every session that descends from `sid` through `start` acts: the bound
/// children of the starts `sid` made, then theirs, at most [`MAX_DEPTH`]
/// levels down. `sid` itself is never in the set.
pub fn descendants(rows: &[Row], sid: &str) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let mut frontier = vec![sid.to_string()];
    for _ in 0..MAX_DEPTH {
        let mut next = Vec::new();
        for parent in &frontier {
            for start in rows.iter().filter(|r| {
                r.kind == Kind::Start && r.from.kind == FromKind::Session && r.from.id == *parent
            }) {
                if let Some(child) = bound_child(rows, &start.id) {
                    if child != sid && out.insert(child.clone()) {
                        next.push(child);
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    out
}

/// The sessions no further act may be delivered to: the bound child of every
/// DELIVERED `start` that a free `stop` row names (`of`), and that child's
/// descendants. A stop of an undelivered start cancels the act instead and
/// marks nothing.
///
/// An operator `stop-lifted` policy row naming a session removes that
/// session AND its descendants from the set, for every stop with a smaller
/// `seq` than the lift. A stop minted after the lift stops again. A lift
/// followed by an operator `stop-lift-undone` row for the same session (the
/// resume it served was never accepted) no longer counts.
pub fn stopped_sessions(rows: &[Row]) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    for stop in rows
        .iter()
        .filter(|r| r.kind == Kind::Stop && r.consent.effective() == Consent::Free)
    {
        let Some(of) = stop.of.as_deref() else {
            continue;
        };
        let Some(start) = rows.iter().find(|r| r.kind == Kind::Start && r.id == of) else {
            continue;
        };
        if !matches!(
            derive_state(start.seq, rows),
            Some(DerivedState::Delivered | DerivedState::Seen | DerivedState::Replied)
        ) {
            continue;
        }
        if let Some(child) = bound_child(rows, &start.id) {
            let mut members = descendants(rows, &child);
            members.insert(child.clone());
            // A lift names a chain member and clears it and everything
            // below it, but only when it is newer than this stop.
            let lifted: std::collections::HashSet<String> = rows
                .iter()
                .filter(|r| {
                    r.kind == Kind::Policy
                        && r.reason.as_deref() == Some(STOP_LIFTED)
                        && r.seq > stop.seq
                        && r.from.kind == FromKind::Operator
                        && !lift_undone(rows, r)
                })
                .filter_map(|r| r.to.as_ref().and_then(|t| t.session_id.clone()))
                .flat_map(|sid| {
                    let mut d = descendants(rows, &sid);
                    d.insert(sid);
                    d
                })
                .collect();
            out.extend(members.into_iter().filter(|m| !lifted.contains(m)));
        }
    }
    out
}

/// The `reason` of the operator policy row that lifts a stop.
pub const STOP_LIFTED: &str = "stop-lifted";

/// The `reason` of the operator policy row that takes a lift back: the resume
/// the lift was written for was never accepted, so the session stays stopped.
pub const STOP_LIFT_UNDONE: &str = "stop-lift-undone";

/// An operator `stop-lift-undone` row for the same session is newer than
/// `lift`.
fn lift_undone(rows: &[Row], lift: &Row) -> bool {
    let sid = lift.to.as_ref().and_then(|t| t.session_id.as_deref());
    rows.iter().any(|u| {
        u.kind == Kind::Policy
            && u.reason.as_deref() == Some(STOP_LIFT_UNDONE)
            && u.seq > lift.seq
            && u.from.kind == FromKind::Operator
            && u.to.as_ref().and_then(|t| t.session_id.as_deref()) == sid
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn paths(tmp: &std::path::Path) -> KbPaths {
        KbPaths::rooted_at(tmp, "daemon")
    }

    fn operator() -> Actor {
        Actor {
            kind: FromKind::Operator,
            id: "operator".into(),
            harness: String::new(),
            strength: Strength::Operator,
        }
    }

    fn session(id: &str) -> Actor {
        Actor {
            kind: FromKind::Session,
            id: id.into(),
            harness: "claude".into(),
            strength: Strength::Claimed,
        }
    }

    fn send(at: i64, body: &str) -> NewRow<'_> {
        let mut n = NewRow::new(at, Kind::Send, session("s-1"));
        n.body_raw = Some(body);
        n
    }

    #[test]
    fn consent_defaults_to_the_restrictive_value_and_a_missing_field_waits_for_the_operator() {
        crate::posture::assert_default_is_restrictive::<Consent>();
        assert_eq!(
            NewRow::new(1, Kind::Send, operator()).consent,
            Consent::Operator
        );
        let line = r#"{"seq":1,"id":"d-1","at":1,"kind":"send","from":{"kind":"session","id":"s","harness":"claude","strength":"claimed"}}"#;
        let row: Row = serde_json::from_str(line).unwrap();
        assert_eq!(row.consent, Consent::Operator);
        assert_eq!(derive_state(1, &[row]), Some(DerivedState::PendingOperator));
    }

    #[test]
    fn caps_are_the_documented_values() {
        assert_eq!(MAX_DEPTH, 3);
        assert_eq!(MAX_CHILDREN_PER_ROOT, 3);
        assert_eq!(RATE_PER_MIN_PER_SENDER, 6);
        assert_eq!(DUPLICATE_WINDOW_SECS, 60);
        assert_eq!(PENDING_EXPIRY_SECS, 300);
        assert_eq!(QUEUE_TTL_SECS, 900);
        assert_eq!(BODY_MAX_BYTES, 32 * 1024);
        assert_eq!(FIELD_MAX_BYTES, 256);
        assert_eq!(RULE_MAX_TTL_SECS, 86_400);
        assert_eq!(AGENT_TERMS_DIVISOR, 2);
        assert_eq!(LEDGER_ROTATE_BYTES, 8 * 1024 * 1024);
        assert_eq!(SCHEMA, "kb-dispatch/1");
    }

    #[test]
    fn append_mints_dense_seq_and_ids_and_reads_back() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        assert!(l.read_rows().unwrap().is_empty());
        let a = l.append(send(10, "hello")).unwrap();
        let b = l.append(send(11, "again")).unwrap();
        assert_eq!((a.seq, a.id.as_str()), (1, "d-1"));
        assert_eq!((b.seq, b.id.as_str()), (2, "d-2"));
        let rows = l.read_rows().unwrap();
        assert_eq!(rows, vec![a, b]);
        let body = rows[0].body.as_ref().unwrap();
        assert_eq!(body.scrubbed, "hello");
        assert_eq!(body.len, 5);
        assert_eq!(body.sha256, sha_hex("hello"));
    }

    #[test]
    fn a_planted_token_never_reaches_disk_or_the_returned_row() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open(&p).unwrap();
        // Built at runtime from parts so the literal is not in the source.
        let token = format!("{}{}", "ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
        let aws = format!("{}{}", "AKIA", "ABCDEFGHIJKLMNOP");
        let mut n = send(1, "");
        let raw = format!("use {token} and {aws} now");
        n.body_raw = Some(&raw);
        let args = format!("curl -H 'x' --data token={token}");
        n.answers = Some(NewAnswers {
            tool: "Bash",
            args_raw: &args,
            question: Some(&token),
        });
        let row = l.append(n).unwrap();
        let on_disk = std::fs::read_to_string(p.dispatch_ledger_file()).unwrap();
        let returned = serde_json::to_string(&row).unwrap();
        for hay in [&on_disk, &returned] {
            assert!(!hay.contains(&token), "token leaked: {hay}");
            assert!(!hay.contains(&aws), "aws key leaked: {hay}");
            assert!(!hay.contains("A1b2C3d4E5f6"), "token body leaked");
        }
        let body = row.body.unwrap();
        assert!(body.scrubbed.contains("[redacted:"));
        // The hash and length are over the scrubbed text.
        assert_eq!(body.sha256, sha_hex(&body.scrubbed));
        assert_eq!(body.len, body.scrubbed.len());
        let a = row.answers.unwrap();
        assert_eq!(a.args_sha, sha_hex(&a.args_scrubbed));
        assert!(!a.args_scrubbed.contains(&token));
    }

    #[test]
    fn a_multi_line_pem_private_key_is_scrubbed_before_it_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open(&p).unwrap();
        let begin = format!("-----BEGIN {} KEY-----", "RSA PRIVATE");
        let end = format!("-----END {} KEY-----", "RSA PRIVATE");
        let raw = format!("here:\n{begin}\nQUJDREVGRw0KSElKS0xNTg==\nTU5PUFFSU1RV\n{end}\nbye");
        let row = l.append(send(1, &raw)).unwrap();
        let on_disk = std::fs::read_to_string(p.dispatch_ledger_file()).unwrap();
        assert!(!on_disk.contains("QUJDREVGRw0K"), "key body on disk");
        assert!(!on_disk.contains("TU5PUFFSU1RV"), "key body on disk");
        assert!(row
            .body
            .unwrap()
            .scrubbed
            .contains("[redacted:private-key]"));
    }

    #[test]
    fn oversize_and_slash_prefixed_bodies_are_refused_and_mint_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open(&p).unwrap();
        let big = "x".repeat(BODY_MAX_BYTES + 1);
        match l.append(send(1, &big)) {
            Err(Error::BadRequest(m)) => assert_eq!(m, "body-too-large"),
            other => panic!("expected body-too-large, got {other:?}"),
        }
        let exact = "y".repeat(BODY_MAX_BYTES);
        assert!(l.append(send(1, &exact)).is_ok());
        // A body may begin with `@` (operator ruling 2026-12-14).
        for kind in [Kind::Send, Kind::Resume, Kind::Ask, Kind::Reply] {
            let mut n = NewRow::new(1, kind, session("s-1"));
            n.body_raw = Some("@file");
            assert!(l.append(n).is_ok(), "{kind:?}");
        }
        // A body may begin with a slash (operator ruling 2026-12-13: slash
        // commands may be delegated), for a start and for a text act.
        let mut n = NewRow::new(1, Kind::Start, session("s-1"));
        n.body_raw = Some("/tmp/x is the target");
        assert!(l.append(n).is_ok());
        let mut n = NewRow::new(1, Kind::Send, session("s-1"));
        n.body_raw = Some("/clear");
        assert!(l.append(n).is_ok());
        // The refusals minted nothing: the only seqs are the seven successes.
        let seqs: Vec<u64> = l.read_rows().unwrap().iter().map(|r| r.seq).collect();
        assert_eq!(seqs, vec![1, 2, 3, 4, 5, 6, 7]);
        // A basename with a slash is refused.
        let mut n = NewRow::new(1, Kind::Start, session("s-1"));
        n.to = Some(Target {
            cwd_basename: "a/b".into(),
            ..Target::default()
        });
        assert!(matches!(l.append(n), Err(Error::BadRequest(_))));
    }

    #[test]
    fn a_failure_before_any_write_returns_err_and_keeps_the_seq() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open(&p).unwrap();
        l.append(send(1, "one")).unwrap();
        // A directory where the ledger file must be makes the open fail.
        std::fs::remove_file(p.dispatch_ledger_file()).unwrap();
        std::fs::create_dir(p.dispatch_ledger_file()).unwrap();
        assert!(l.append(send(2, "two")).is_err());
        std::fs::remove_dir(p.dispatch_ledger_file()).unwrap();
        // The failed attempt did not consume seq 2.
        let r = l.append(send(3, "three")).unwrap();
        assert_eq!(r.seq, 2);
    }

    #[test]
    fn a_new_ledger_is_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open(&p).unwrap();
        l.append(send(1, "one")).unwrap();
        let mode = |file: PathBuf| std::fs::metadata(file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(p.dispatch_ledger_file()), 0o600);
        // A rotation writes both files anew.
        let l = DispatchLedger::open_with(&p, 1).unwrap();
        l.append(send(2, "two")).unwrap();
        assert_eq!(mode(p.dispatch_archive_file(1)), 0o600);
        assert_eq!(mode(p.dispatch_ledger_file()), 0o600);
    }

    #[test]
    fn a_torn_tail_is_skipped_and_its_seq_is_never_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open(&p).unwrap();
        l.append(send(1, "one")).unwrap();
        drop(l);
        // A crash mid-append: a fragment of row 2, no newline.
        let mut f = OpenOptions::new()
            .append(true)
            .open(p.dispatch_ledger_file())
            .unwrap();
        f.write_all(br#"{"seq":2,"id":"d-2","at":5,"ki"#).unwrap();
        drop(f);
        let l = DispatchLedger::open(&p).unwrap();
        assert_eq!(l.read_rows().unwrap().len(), 1);
        let r = l.append(send(6, "three")).unwrap();
        assert_eq!(r.seq, 3, "the fragment's seq 2 must not be minted again");
        let rows = l.read_rows().unwrap();
        assert_eq!(rows.iter().map(|r| r.seq).collect::<Vec<_>>(), vec![1, 3]);
        // The new row did not fuse with the fragment: the file reopens clean.
        let l2 = DispatchLedger::open(&p).unwrap();
        assert_eq!(l2.append(send(7, "four")).unwrap().seq, 4);
    }

    #[test]
    fn concurrent_appends_keep_seq_dense_and_file_order_equals_seq_order() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = Arc::new(DispatchLedger::open(&p).unwrap());
        let mut hs = Vec::new();
        for t in 0..8 {
            let l = Arc::clone(&l);
            hs.push(std::thread::spawn(move || {
                for i in 0..50 {
                    let body = format!("t{t}-{i}");
                    l.append(send(1, &body)).unwrap();
                }
            }));
        }
        for h in hs {
            h.join().unwrap();
        }
        let text = std::fs::read_to_string(p.dispatch_ledger_file()).unwrap();
        assert!(text.ends_with('\n'));
        let mut seqs = Vec::new();
        for line in text.lines() {
            let row: Row = serde_json::from_str(line).expect("no torn line");
            assert_eq!(row.id, format!("d-{}", row.seq));
            seqs.push(row.seq);
        }
        assert_eq!(seqs, (1..=400).collect::<Vec<u64>>());
    }

    #[test]
    fn rotation_continues_seq_carries_the_policy_and_archives_stay_readable() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open_with(&p, 400).unwrap();
        let pause = policy(&l, 0, "pause", None);
        for i in 1..12 {
            l.append(filler(i, &format!("message number {i}"))).unwrap();
        }
        assert!(p.dispatch_archive_file(1).is_file(), "no archive written");
        assert!(p.dispatch_archive_file(2).is_file(), "no second archive");
        let current = l.read_rows().unwrap();
        let all = l.read_all_generations().unwrap();
        assert_eq!(all.len(), 12);
        assert_eq!(
            all.iter().map(|r| r.seq).collect::<Vec<_>>(),
            (1..=12).collect::<Vec<u64>>()
        );
        // A reader sees the current generation only: the pause, which came
        // along, and the messages since the last rotation, which did not.
        assert!(current.len() < 12);
        assert_eq!(current[0], pause, "the same row, id and seq included");
        assert_eq!(
            current.iter().filter(|r| r.kind == Kind::Policy).count(),
            1,
            "carried once, however many rotations there were"
        );
        assert!(current.windows(2).all(|w| w[0].seq < w[1].seq));
        assert_eq!(current.last().unwrap().seq, 12);
        // Reopen: head and generation are recovered; seq continues.
        drop(l);
        let l = DispatchLedger::open_with(&p, 400).unwrap();
        let next = l.append(send(99, "after reopen")).unwrap();
        assert_eq!(next.seq, 13);
        // A rotation that leaves the current file empty recovers the head
        // from the newest archive.
        let tmp2 = tempfile::tempdir().unwrap();
        let p2 = paths(tmp2.path());
        std::fs::create_dir_all(p2.dispatch_dir()).unwrap();
        let row = Row {
            seq: 41,
            id: "d-41".into(),
            at: 0,
            kind: Kind::Send,
            from: session("s"),
            to: None,
            parent: None,
            depth: 0,
            root: None,
            body: None,
            answers: None,
            rule_id: None,
            of: None,
            state: None,
            reason: None,
            consent: Consent::Free,
        };
        std::fs::write(
            p2.dispatch_archive_file(3),
            format!("{}\n", serde_json::to_string(&row).unwrap()),
        )
        .unwrap();
        let l2 = DispatchLedger::open(&p2).unwrap();
        assert_eq!(l2.append(send(1, "x")).unwrap().seq, 42);
        assert!(p2.dispatch_ledger_file().is_file());
        // A crash between a rotation and its append leaves carried rows only:
        // their old seqs are not the head.
        let tmp3 = tempfile::tempdir().unwrap();
        let p3 = paths(tmp3.path());
        std::fs::create_dir_all(p3.dispatch_dir()).unwrap();
        let line = format!("{}\n", serde_json::to_string(&row).unwrap());
        std::fs::write(p3.dispatch_archive_file(1), line).unwrap();
        let line = format!("{}\n", serde_json::to_string(&pause).unwrap());
        std::fs::write(p3.dispatch_ledger_file(), line).unwrap();
        let l3 = DispatchLedger::open(&p3).unwrap();
        assert_eq!(l3.append(send(1, "x")).unwrap().seq, 42);
    }

    /// An operator policy row, as the ops routes write it.
    fn policy(l: &DispatchLedger, at: i64, reason: &str, sid: Option<&str>) -> Row {
        let mut n = NewRow::new(at, Kind::Policy, operator());
        n.consent = Consent::Free;
        n.reason = Some(reason.into());
        n.to = sid.map(|s| Target {
            session_id: Some(s.into()),
            ..Target::default()
        });
        l.append(n).unwrap()
    }

    fn rule(l: &DispatchLedger, at: i64, of: Option<&Row>) -> Row {
        let mut n = NewRow::new(at, Kind::Rule, operator());
        n.consent = Consent::Free;
        match of {
            None => n.body_raw = Some("the rule"),
            Some(r) => n.of = Some(r.id.clone()),
        }
        l.append(n).unwrap()
    }

    /// A row nothing rests on: a rotation leaves it in the archive.
    fn filler(at: i64, why: &str) -> NewRow<'static> {
        let mut n = NewRow::new(at, Kind::Outcome, operator());
        n.of = Some("d-0".into());
        n.state = Some(OutcomeState::Delivered);
        n.reason = Some(why.into());
        n
    }

    /// Append settled rows until `l` has rotated `times` more times.
    fn force_rotations(l: &DispatchLedger, p: &KbPaths, at: i64, times: u32) {
        let from = l.inner.lock().unwrap().generation;
        for _ in 0..500 {
            if l.inner.lock().unwrap().generation >= from + times {
                assert!(p.dispatch_archive_file(from + times - 1).is_file());
                return;
            }
            l.append(filler(at, "filler")).unwrap();
        }
        panic!("the ledger never rotated");
    }

    #[test]
    fn a_rotation_carries_the_acts_nobody_has_settled_and_no_settled_one() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open_with(&p, 40_000).unwrap();
        let ab = bound_start(&l, 1, "a", "b");
        let act = |from: &str, consent: Consent, words: &str| {
            let mut n = NewRow::new(3, Kind::Send, session(from));
            n.consent = consent;
            n.body_raw = Some(words);
            n.to = Some(Target {
                session_id: Some("b".into()),
                ..Target::default()
            });
            l.append(n).unwrap()
        };
        let on = |at: i64, kind: Kind, of: &Row, state: Option<OutcomeState>| {
            let mut n = NewRow::new(at, kind, operator());
            n.of = Some(of.id.clone());
            n.state = state;
            l.append(n).unwrap()
        };
        let pending = act("x", Consent::Operator, "words that wait");
        let queued = act("a", Consent::Free, "words in the queue");
        on(4, Kind::Outcome, &queued, Some(OutcomeState::Queued));
        let approved = act("x", Consent::Operator, "words before the edit");
        let mut n = NewRow::new(4, Kind::Approve, operator());
        n.of = Some(approved.id.clone());
        n.reason = Some("edited".into());
        n.body_raw = Some("the operator's words");
        let edit = l.append(n).unwrap();
        // A stranger's stop names its target in `parent` only.
        let mut n = NewRow::new(4, Kind::Stop, session("x"));
        n.parent = Some(ab.id.clone());
        let stop = l.append(n).unwrap();
        let denied = act("x", Consent::Operator, "denied");
        on(4, Kind::Deny, &denied, None);
        let delivered = act("a", Consent::Free, "delivered");
        on(4, Kind::Outcome, &delivered, Some(OutcomeState::Delivered));
        let expired = act("x", Consent::Operator, "expired");
        on(4, Kind::Outcome, &expired, Some(OutcomeState::Expired));

        force_rotations(&l, &p, 5, 2);
        let rows = l.read_rows().unwrap();
        for r in [&pending, &queued, &approved, &edit, &stop] {
            assert_eq!(
                rows.iter().find(|c| c.id == r.id),
                Some(r),
                "the same row: seq, time and stored text included"
            );
        }
        for r in [&denied, &delivered, &expired] {
            assert!(
                !rows
                    .iter()
                    .any(|c| c.id == r.id || c.of.as_ref() == Some(&r.id)),
                "{r:?} was settled"
            );
        }
        let state = |r: &Row| derive_state(r.seq, &l.read_rows().unwrap()).unwrap();
        assert_eq!(state(&pending), DerivedState::PendingOperator);
        assert_eq!(state(&stop), DerivedState::PendingOperator);
        assert_eq!(state(&queued), DerivedState::Queued);
        assert_eq!(state(&approved), DerivedState::Queued);
        // The stop still finds the start it names, and the child it closes.
        assert_eq!(state(&ab), DerivedState::Delivered);
        assert_eq!(bound_child(&rows, &ab.id).as_deref(), Some("b"));

        // All of them can be answered, and are left behind once they are.
        on(6, Kind::Approve, &pending, None);
        assert_eq!(state(&pending), DerivedState::Queued);
        on(6, Kind::Outcome, &pending, Some(OutcomeState::Delivered));
        assert_eq!(state(&pending), DerivedState::Delivered);
        for r in [&queued, &approved, &stop] {
            on(6, Kind::Deny, r, None);
            assert_eq!(state(r), DerivedState::Refused("denied".into()));
        }
        force_rotations(&l, &p, 7, 2);
        let rows = l.read_rows().unwrap();
        assert!(rows.iter().all(|r| !is_act(r.kind)), "{rows:?}");
    }

    #[test]
    fn a_rotation_carries_every_policy_row_that_still_has_an_effect_and_no_other() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open_with(&p, 4_000).unwrap();
        let old_rule = rule(&l, 0, None);
        policy(&l, 1, "pause", None);
        policy(&l, 1, "unpause", None);
        let pause = policy(&l, 1, "pause", None);
        policy(&l, 1, "hands-off", Some("s-on"));
        policy(&l, 1, "hands-on", Some("s-on"));
        let off = policy(&l, 1, "hands-off", Some("s-off"));
        let kept = rule(&l, 1, None);
        let revoked = rule(&l, 1, None);
        let revoke = rule(&l, 1, Some(&revoked));
        // The clock of a later rotation: `old_rule` is a day old and over.
        force_rotations(&l, &p, RULE_MAX_TTL_SECS, 2);
        let rows = l.read_rows().unwrap();
        let carried: Vec<&Row> = rows.iter().filter(|r| r.kind != Kind::Outcome).collect();
        assert_eq!(
            carried,
            [&pause, &off, &kept, &revoked, &revoke],
            "whole rows, bodies included, in seq order"
        );
        assert!(!rows.iter().any(|r| r.id == old_rule.id));
        // A lift is not carried and does not have to be: no pause is left.
        policy(&l, RULE_MAX_TTL_SECS, "unpause", None);
        policy(&l, RULE_MAX_TTL_SECS, "hands-on", Some("s-off"));
        force_rotations(&l, &p, 2 * RULE_MAX_TTL_SECS, 2);
        let rows = l.read_rows().unwrap();
        assert!(rows.iter().all(|r| r.kind == Kind::Outcome));
        // The archives still hold all of it, each row once.
        let all = l.read_all_generations().unwrap();
        let head = all.last().unwrap().seq;
        assert_eq!(seqs_of(&all), (1..=head).collect::<Vec<u64>>());
    }

    #[test]
    fn a_stopped_chain_stays_stopped_after_a_rotation_and_a_lifted_one_stays_open() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open_with(&p, 40_000).unwrap();
        // a -> b -> c -> d: b stopped, then lifted, then c stopped again; the
        // lift names an ancestor of the older stop.
        let ab = bound_start(&l, 1, "a", "b");
        let bc = bound_start(&l, 3, "b", "c");
        let cd = bound_start(&l, 5, "c", "d");
        stop_row(&l, 7, &cd.id);
        stop_row(&l, 8, &ab.id);
        lift_row(&l, 9, "b", operator());
        stop_row(&l, 10, &bc.id);
        lift_row(&l, 11, "d", operator());
        // x -> y: stopped and lifted for good. m -> n: never stopped.
        let xy = bound_start(&l, 12, "x", "y");
        stop_row(&l, 14, &xy.id);
        lift_row(&l, 15, "y", operator());
        bound_start(&l, 16, "m", "n");
        // e -> f waited for the operator's approve before it was bound.
        let mut n = NewRow::new(18, Kind::Start, session("e"));
        n.body_raw = Some("words of the start");
        let ef = l.append(n).unwrap();
        let mut n = NewRow::new(19, Kind::Approve, operator());
        n.of = Some(ef.id.clone());
        l.append(n).unwrap();
        let mut n = NewRow::new(20, Kind::Outcome, operator());
        n.of = Some(ef.id.clone());
        n.state = Some(OutcomeState::Delivered);
        n.to = Some(Target {
            session_id: Some("f".into()),
            ..Target::default()
        });
        l.append(n).unwrap();
        stop_row(&l, 21, &ef.id);
        assert_eq!(stopped(&l), ["c", "f"]);

        force_rotations(&l, &p, 30, 2);
        assert_eq!(stopped(&l), ["c", "f"], "the same sessions, no more");
        let rows = l.read_rows().unwrap();
        assert_eq!(derive_state(ef.seq, &rows), Some(DerivedState::Delivered));
        let start = rows.iter().find(|r| r.id == ef.id).unwrap();
        assert!(start.body.is_none(), "the words stay in the archive");
        assert!(l
            .read_all_generations()
            .unwrap()
            .iter()
            .any(|r| r.id == ef.id && r.body.is_some()));
        for gone in ["y", "n"] {
            assert!(
                !rows.iter().any(|r| r
                    .to
                    .as_ref()
                    .is_some_and(|t| t.session_id.as_deref() == Some(gone))),
                "{gone} has no stop to keep"
            );
        }
        // The policy that came along still answers to new rows.
        lift_row(&l, 31, "f", operator());
        assert_eq!(stopped(&l), ["c"]);
    }

    #[test]
    fn a_carry_over_past_the_threshold_does_not_rotate_on_every_append() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open_with(&p, 1_000).unwrap();
        for i in 0..20 {
            policy(&l, 1, "hands-off", Some(&format!("s-{i}")));
        }
        force_rotations(&l, &p, 2, 1);
        let from = l.inner.lock().unwrap().generation;
        let begun = std::fs::metadata(p.dispatch_ledger_file()).unwrap().len();
        assert!(begun > 1_000, "the premise: {begun}");
        for _ in 0..3 {
            l.append(send(3, "x")).unwrap();
        }
        assert_eq!(l.inner.lock().unwrap().generation, from);
        assert_eq!(
            l.read_rows()
                .unwrap()
                .iter()
                .filter(|r| r.kind == Kind::Policy)
                .count(),
            20
        );
    }

    #[test]
    fn rows_serialize_with_the_documented_wire_shape() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        let mut n = send(5, "hi");
        n.to = Some(Target {
            session_id: Some("sess".into()),
            term_id: None,
            harness: "omp".into(),
            cwd_basename: "proj".into(),
        });
        n.consent = Consent::Operator;
        let row = l.append(n).unwrap();
        let v: serde_json::Value = serde_json::to_value(&row).unwrap();
        assert_eq!(v["kind"], "send");
        assert_eq!(v["from"]["kind"], "session");
        assert_eq!(v["from"]["strength"], "claimed");
        assert_eq!(v["consent"], "operator");
        assert_eq!(v["to"]["cwd_basename"], "proj");
        assert!(v.get("term_id").is_none() && v["to"].get("term_id").is_none());
        assert_eq!(v["body"]["len"], 2);
        // Forward compat: an unknown kind and unknown fields still parse.
        let line = r#"{"seq":9,"id":"d-9","at":1,"kind":"teleport","extra":1,"from":{"kind":"unknown","strength":"claimed"}}"#;
        let r: Row = serde_json::from_str(line).unwrap();
        assert_eq!(r.kind, Kind::Unknown);
    }

    // -- failed appends burn the seq ---------------------------------------

    fn seqs_of(rows: &[Row]) -> Vec<u64> {
        rows.iter().map(|r| r.seq).collect()
    }

    #[test]
    fn a_sync_failure_after_the_line_landed_burns_the_seq() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open(&p).unwrap();
        l.append(send(1, "one")).unwrap();
        *l.inject.lock().unwrap() = Some(FailAt::Sync);
        assert!(l.append(send(2, "two")).is_err());
        // The line is on disk and parses: seq 2 must never be minted again.
        assert_eq!(seqs_of(&l.read_rows().unwrap()), vec![1, 2]);
        let r = l.append(send(3, "three")).unwrap();
        assert_eq!(r.seq, 3);
        let rows = l.read_rows().unwrap();
        assert_eq!(seqs_of(&rows), vec![1, 2, 3]);
        drop(l);
        let l2 = DispatchLedger::open(&p).unwrap();
        assert_eq!(l2.append(send(4, "four")).unwrap().seq, 4);
    }

    #[test]
    fn reopening_straight_after_an_injected_failure_skips_the_burned_seq() {
        for at in [FailAt::Sync, FailAt::Write] {
            let tmp = tempfile::tempdir().unwrap();
            let p = paths(tmp.path());
            let l = DispatchLedger::open(&p).unwrap();
            l.append(send(1, "one")).unwrap();
            *l.inject.lock().unwrap() = Some(at);
            assert!(l.append(send(2, "two")).is_err());
            drop(l);
            let l2 = DispatchLedger::open(&p).unwrap();
            assert_eq!(l2.append(send(3, "three")).unwrap().seq, 3);
        }
    }

    #[test]
    fn a_write_failure_after_a_partial_write_burns_the_seq() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open(&p).unwrap();
        l.append(send(1, "one")).unwrap();
        *l.inject.lock().unwrap() = Some(FailAt::Write);
        assert!(l.append(send(2, "two")).is_err());
        // Half a line is on disk: not a row, but its seq is still taken.
        assert_eq!(seqs_of(&l.read_rows().unwrap()), vec![1]);
        let r = l.append(send(3, "three")).unwrap();
        assert_eq!(r.seq, 3);
        assert_eq!(seqs_of(&l.read_rows().unwrap()), vec![1, 3]);
        drop(l);
        let l2 = DispatchLedger::open(&p).unwrap();
        assert_eq!(l2.append(send(4, "four")).unwrap().seq, 4);
        assert_eq!(seqs_of(&l2.read_rows().unwrap()), vec![1, 3, 4]);
    }

    // -- forward compatibility ----------------------------------------------

    #[test]
    fn rows_from_a_newer_binary_are_kept_not_torn() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        std::fs::create_dir_all(p.dispatch_dir()).unwrap();
        let lines = [
            r#"{"seq":1,"id":"d-1","at":1,"kind":"send","from":{"kind":"session","id":"s","harness":"claude","strength":"verified"},"consent":"free"}"#,
            r#"{"seq":2,"id":"d-2","at":2,"kind":"send","from":{"kind":"robot","id":"r","harness":"x","strength":"claimed"},"consent":"free"}"#,
            r#"{"seq":3,"id":"d-3","at":3,"kind":"send","from":{"kind":"session","id":"s","harness":"claude","strength":"claimed"},"consent":"maybe"}"#,
        ];
        std::fs::write(p.dispatch_ledger_file(), format!("{}\n", lines.join("\n"))).unwrap();
        let l = DispatchLedger::open(&p).unwrap();
        let rows = l.read_rows().unwrap();
        assert_eq!(seqs_of(&rows), vec![1, 2, 3]);
        assert_eq!(rows[0].from.strength, Strength::Unknown);
        assert_eq!(rows[0].from.strength.effective(), Strength::Claimed);
        assert_eq!(rows[1].from.kind, FromKind::Unknown);
        assert_eq!(rows[2].consent, Consent::Unknown);
        assert_eq!(rows[2].consent.effective(), Consent::Operator);
        assert_eq!(derive_state(3, &rows), Some(DerivedState::PendingOperator));
        // None was dropped as torn: the head is 3, the next seq is 4.
        assert_eq!(l.append(send(9, "next")).unwrap().seq, 4);
        // An unknown value re-serialises as "unknown", never as the original.
        let v = serde_json::to_value(&rows[0]).unwrap();
        assert_eq!(v["from"]["strength"], "unknown");
    }

    // -- scrub and cap every free string -----------------------------------

    fn planted() -> String {
        format!("{}{}", "ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8")
    }

    /// Every caller-supplied short free string a row can carry.
    const FIELDS: [&str; 11] = [
        "reason",
        "from.id",
        "from.harness",
        "to.session_id",
        "to.term_id",
        "to.harness",
        "to.cwd_basename",
        "rule_id",
        "parent",
        "root",
        "of",
    ];

    /// A `start` row whose `field` carries `v`.
    fn with_field(which: &str, v: &str) -> NewRow<'static> {
        let mut n = NewRow::new(1, Kind::Start, session("s-1"));
        let s = Some(v.to_string());
        let mut t = Target::default();
        match which {
            "reason" => n.reason = s,
            "from.id" => n.from.id = v.to_string(),
            "from.harness" => n.from.harness = v.to_string(),
            "to.session_id" => t.session_id = s,
            "to.term_id" => t.term_id = s,
            "to.harness" => t.harness = v.to_string(),
            "to.cwd_basename" => t.cwd_basename = v.to_string(),
            "rule_id" => n.rule_id = s,
            "parent" => n.parent = s,
            "root" => n.root = s,
            "of" => n.of = s,
            other => panic!("unknown field {other}"),
        }
        if which.starts_with("to.") {
            n.to = Some(t);
        }
        n
    }

    #[test]
    fn a_planted_token_in_any_free_string_never_reaches_disk_or_the_row() {
        let token = planted();
        for name in FIELDS {
            let tmp = tempfile::tempdir().unwrap();
            let p = paths(tmp.path());
            let l = DispatchLedger::open(&p).unwrap();
            let row = l
                .append(with_field(name, &token))
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));
            let on_disk = std::fs::read_to_string(p.dispatch_ledger_file()).unwrap();
            let returned = serde_json::to_string(&row).unwrap();
            for hay in [&on_disk, &returned] {
                assert!(!hay.contains(&token), "{name}: token leaked: {hay}");
                assert!(!hay.contains("A1b2C3d4E5f6"), "{name}: token body leaked");
                assert!(hay.contains("[redacted:"), "{name}: not scrubbed: {hay}");
            }
        }
    }

    #[test]
    fn a_planted_token_in_answers_tool_never_reaches_disk_or_the_row() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open(&p).unwrap();
        let token = planted();
        let mut n = NewRow::new(1, Kind::Answer, session("s-1"));
        n.answers = Some(NewAnswers {
            tool: &token,
            args_raw: "ls",
            question: None,
        });
        let row = l.append(n).unwrap();
        let on_disk = std::fs::read_to_string(p.dispatch_ledger_file()).unwrap();
        let returned = serde_json::to_string(&row).unwrap();
        for hay in [&on_disk, &returned] {
            assert!(!hay.contains("A1b2C3d4E5f6"), "tool leaked: {hay}");
            assert!(hay.contains("[redacted:"));
        }
    }

    #[test]
    fn an_over_cap_free_string_is_refused_and_mints_nothing() {
        let over = "x".repeat(FIELD_MAX_BYTES + 1);
        let exact = "y".repeat(FIELD_MAX_BYTES);
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let l = DispatchLedger::open(&p).unwrap();
        let mut minted = 0u64;
        for name in FIELDS {
            match l.append(with_field(name, &over)) {
                Err(Error::BadRequest(m)) => assert_eq!(m, "field-too-long", "{name}"),
                other => panic!("{name}: expected field-too-long, got {other:?}"),
            }
            // Nothing was minted: the exact-cap value takes the next seq.
            minted += 1;
            assert_eq!(
                l.append(with_field(name, &exact)).unwrap().seq,
                minted,
                "{name}"
            );
        }
        let mut n = NewRow::new(1, Kind::Answer, session("s-1"));
        n.answers = Some(NewAnswers {
            tool: &over,
            args_raw: "ls",
            question: None,
        });
        match l.append(n) {
            Err(Error::BadRequest(m)) => assert_eq!(m, "field-too-long"),
            other => panic!("answers.tool: expected field-too-long, got {other:?}"),
        }
        assert_eq!(seqs_of(&l.read_rows().unwrap()).len() as u64, minted);
        // The question keeps the body cap, not the field cap.
        let q = "q".repeat(FIELD_MAX_BYTES + 1);
        let mut n = NewRow::new(1, Kind::Answer, session("s-1"));
        n.answers = Some(NewAnswers {
            tool: "Bash",
            args_raw: "ls",
            question: Some(&q),
        });
        assert_eq!(l.append(n).unwrap().seq, minted + 1);
    }

    #[test]
    fn an_at_prefix_is_accepted_whatever_leads_it_and_is_stored_untrimmed() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        let mut seq = 0;
        for ok in ["\n@clear", "  @x", "\t\n @y", "\u{a0}@z", "@file"] {
            for kind in [Kind::Send, Kind::Resume, Kind::Ask, Kind::Reply] {
                let mut n = NewRow::new(1, kind, session("s-1"));
                n.body_raw = Some(ok);
                let row = l.append(n).unwrap_or_else(|e| panic!("{ok:?}: {e:?}"));
                seq += 1;
                assert_eq!(row.seq, seq);
                assert_eq!(row.body.unwrap().scrubbed, ok);
            }
        }
        // The body cap still refuses an `@` body, and mints nothing.
        let big = format!("@{}", "x".repeat(BODY_MAX_BYTES));
        match l.append(send(1, &big)) {
            Err(Error::BadRequest(m)) => assert_eq!(m, "body-too-large"),
            other => panic!("expected body-too-large, got {other:?}"),
        }
        assert_eq!(l.read_rows().unwrap().len() as u64, seq);
        // A slash that is not leading is fine, and the stored body is not trimmed.
        let ok = l.append(send(1, "hello /x")).unwrap();
        assert_eq!(ok.seq, seq + 1);
        let mut n = NewRow::new(1, Kind::Start, session("s-1"));
        n.body_raw = Some("  /tmp/x");
        let row = l.append(n).unwrap();
        assert_eq!(row.body.unwrap().scrubbed, "  /tmp/x");
    }

    // -- derivation ---------------------------------------------------------

    #[derive(Deserialize)]
    struct GoldenCase {
        name: String,
        row_seq: u64,
        rows: Vec<Row>,
        expect: Option<String>,
        /// `consent_bypass` expectation; absent means `false`.
        #[serde(default)]
        expect_flag: Option<bool>,
    }

    #[test]
    fn derive_state_goldens() {
        let cases: Vec<GoldenCase> =
            serde_json::from_str(include_str!("dispatch.golden.json")).unwrap();
        assert!(cases.len() >= 14, "the golden file lost cases");
        for c in &cases {
            let got = derive_state(c.row_seq, &c.rows).map(|s| s.as_wire());
            assert_eq!(got, c.expect, "golden case `{}`", c.name);
            // Order of the slice never matters.
            let mut rev = c.rows.clone();
            rev.reverse();
            let got_rev = derive_state(c.row_seq, &rev).map(|s| s.as_wire());
            assert_eq!(got_rev, c.expect, "golden case `{}` (reversed)", c.name);
            let flag = c.expect_flag.unwrap_or(false);
            assert_eq!(
                consent_bypass(c.row_seq, &c.rows),
                flag,
                "golden case `{}` flag",
                c.name
            );
            assert_eq!(
                consent_bypass(c.row_seq, &rev),
                flag,
                "golden case `{}` flag (reversed)",
                c.name
            );
        }
        // Every output state is covered at least once.
        let wants = [
            "pending-operator",
            "queued",
            "delivered",
            "seen",
            "replied",
            "refused:denied",
            "expired",
            "cancelled",
            "ended",
        ];
        for w in wants {
            assert!(
                cases.iter().any(|c| c.expect.as_deref() == Some(w)),
                "no golden case expects `{w}`"
            );
        }
        assert!(cases.iter().any(|c| c
            .expect
            .as_deref()
            .is_some_and(|e| e.starts_with("refused:") && e != "refused:denied")));
    }

    #[test]
    fn an_interrupt_row_is_never_written_free() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        for consent in [Consent::Free, Consent::Unknown] {
            let mut n = NewRow::new(1, Kind::Interrupt, session("s-1"));
            n.body_raw = Some("stop and read this");
            n.consent = consent;
            match l.append(n) {
                Err(Error::BadRequest(m)) => assert_eq!(m, "interrupt-never-free"),
                other => panic!("expected interrupt-never-free, got {other:?}"),
            }
        }
        assert!(l.read_rows().unwrap().is_empty(), "a refusal minted a row");
        let mut n = NewRow::new(1, Kind::Interrupt, session("s-1"));
        n.body_raw = Some("stop and read this");
        n.consent = Consent::Operator;
        let row = l.append(n).unwrap();
        let rows = l.read_rows().unwrap();
        assert_eq!(
            derive_state(row.seq, &rows),
            Some(DerivedState::PendingOperator)
        );
    }

    #[test]
    fn derive_state_is_derived_from_the_ledger_it_reads_back() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        let mut act = send(1, "do it");
        act.consent = Consent::Operator;
        let act = l.append(act).unwrap();
        let rows = l.read_rows().unwrap();
        assert_eq!(
            derive_state(act.seq, &rows),
            Some(DerivedState::PendingOperator)
        );
        let mut ap = NewRow::new(2, Kind::Approve, operator());
        ap.of = Some(act.id.clone());
        l.append(ap).unwrap();
        let mut out = NewRow::new(3, Kind::Outcome, operator());
        out.of = Some(act.id.clone());
        out.state = Some(OutcomeState::Delivered);
        l.append(out).unwrap();
        let rows = l.read_rows().unwrap();
        assert_eq!(derive_state(act.seq, &rows), Some(DerivedState::Delivered));
        assert_eq!(derive_state(999, &rows), None);
    }

    /// DRAFTQ: a `queued` outcome row carrying a hold reason is still
    /// `queued`; the reason never changes the derived state.
    #[test]
    fn a_queued_row_with_a_reason_still_derives_queued() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        let mut act = send(1, "do it");
        act.consent = Consent::Operator;
        let act = l.append(act).unwrap();
        let mut ap = NewRow::new(2, Kind::Approve, operator());
        ap.of = Some(act.id.clone());
        l.append(ap).unwrap();
        let mut q = NewRow::new(3, Kind::Outcome, operator());
        q.of = Some(act.id.clone());
        q.state = Some(OutcomeState::Queued);
        q.reason = Some("held:operator-typing".to_string());
        l.append(q).unwrap();
        let rows = l.read_rows().unwrap();
        assert_eq!(derive_state(act.seq, &rows), Some(DerivedState::Queued));
    }

    #[test]
    fn seen_unconfirmed_is_a_label_not_a_state() {
        let mk = |seq: u64,
                  kind: Kind,
                  of: Option<&str>,
                  st: Option<OutcomeState>,
                  why: Option<&str>| Row {
            seq,
            id: format!("d-{seq}"),
            at: 0,
            kind,
            from: session("s"),
            to: None,
            parent: None,
            depth: 0,
            root: None,
            body: None,
            answers: None,
            rule_id: None,
            of: of.map(str::to_string),
            state: st,
            reason: why.map(str::to_string),
            consent: Consent::Free,
        };
        let rows = vec![
            mk(1, Kind::Send, None, None, None),
            mk(
                2,
                Kind::Outcome,
                Some("d-1"),
                Some(OutcomeState::Seen),
                Some("unconfirmed"),
            ),
        ];
        assert_eq!(derive_state(1, &rows), Some(DerivedState::Seen));
        assert!(seen_is_unconfirmed(1, &rows));
        let confirmed = vec![
            mk(1, Kind::Send, None, None, None),
            mk(
                2,
                Kind::Outcome,
                Some("d-1"),
                Some(OutcomeState::Seen),
                None,
            ),
        ];
        assert!(!seen_is_unconfirmed(1, &confirmed));
    }

    // -- chains -------------------------------------------------------------

    /// Append a free `start` from `from`, bound (delivered) to `child`.
    fn bound_start(l: &DispatchLedger, at: i64, from: &str, child: &str) -> Row {
        let mut n = NewRow::new(at, Kind::Start, session(from));
        n.consent = Consent::Free;
        n.body_raw = Some("go");
        let act = l.append(n).unwrap();
        let mut o = NewRow::new(at + 1, Kind::Outcome, operator());
        o.of = Some(act.id.clone());
        o.state = Some(OutcomeState::Delivered);
        o.to = Some(Target {
            session_id: Some(child.into()),
            term_id: Some("t-1".into()),
            harness: "claude".into(),
            cwd_basename: String::new(),
        });
        l.append(o).unwrap();
        act
    }

    #[test]
    fn descendants_follow_bound_children_transitively_and_stop_at_the_depth_bound() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        bound_start(&l, 1, "a", "b");
        bound_start(&l, 3, "b", "c");
        bound_start(&l, 5, "c", "d");
        bound_start(&l, 7, "d", "e");
        // An unbound start (no delivered outcome) binds nobody.
        let mut n = NewRow::new(9, Kind::Start, session("a"));
        n.consent = Consent::Free;
        n.body_raw = Some("pending");
        l.append(n).unwrap();
        let rows = l.read_rows().unwrap();
        let d = descendants(&rows, "a");
        let mut got: Vec<&str> = d.iter().map(String::as_str).collect();
        got.sort_unstable();
        assert_eq!(got, ["b", "c", "d"], "three levels, never the fourth");
        assert!(descendants(&rows, "b").contains("c"));
        assert!(!descendants(&rows, "b").contains("a"), "never an ancestor");
        assert!(descendants(&rows, "stranger").is_empty());
        assert!(!descendants(&rows, "a").contains("a"));
    }

    #[test]
    fn a_start_cycle_cannot_loop_descendants() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        bound_start(&l, 1, "a", "b");
        bound_start(&l, 3, "b", "a");
        let rows = l.read_rows().unwrap();
        let d = descendants(&rows, "a");
        assert!(d.contains("b") && !d.contains("a"), "{d:?}");
    }

    #[test]
    fn stopped_sessions_names_the_child_and_its_descendants_of_a_delivered_start_only() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        let first = bound_start(&l, 1, "a", "b");
        bound_start(&l, 3, "b", "c");
        let queued = {
            let mut n = NewRow::new(5, Kind::Start, session("a"));
            n.consent = Consent::Free;
            n.body_raw = Some("queued");
            l.append(n).unwrap()
        };
        // A free stop of the queued start cancels it and marks nothing; a
        // stop row that waits for the operator (no `of`) marks nothing.
        let mut s = NewRow::new(6, Kind::Stop, session("a"));
        s.consent = Consent::Free;
        s.of = Some(queued.id.clone());
        l.append(s).unwrap();
        let mut s = NewRow::new(7, Kind::Stop, session("x"));
        s.consent = Consent::Operator;
        s.parent = Some(first.id.clone());
        l.append(s).unwrap();
        assert!(stopped_sessions(&l.read_rows().unwrap()).is_empty());
        let mut s = NewRow::new(8, Kind::Stop, session("a"));
        s.consent = Consent::Free;
        s.of = Some(first.id.clone());
        l.append(s).unwrap();
        let rows = l.read_rows().unwrap();
        let mut got: Vec<String> = stopped_sessions(&rows).into_iter().collect();
        got.sort();
        assert_eq!(got, ["b", "c"]);
        // The stop of a delivered start leaves the start delivered.
        assert_eq!(
            derive_state(first.seq, &rows),
            Some(DerivedState::Delivered)
        );
    }

    /// A free stop and the outcome that records it, as the route writes them.
    fn stop_row(l: &DispatchLedger, at: i64, of: &str) {
        let mut s = NewRow::new(at, Kind::Stop, session("a"));
        s.consent = Consent::Free;
        s.of = Some(of.to_string());
        let stop = l.append(s).unwrap();
        let mut o = NewRow::new(at, Kind::Outcome, operator());
        o.of = Some(stop.id);
        o.state = Some(OutcomeState::Delivered);
        o.reason = Some("recorded".into());
        l.append(o).unwrap();
    }

    fn lift_row(l: &DispatchLedger, at: i64, sid: &str, from: Actor) {
        let mut p = NewRow::new(at, Kind::Policy, from);
        p.consent = Consent::Free;
        p.reason = Some(STOP_LIFTED.into());
        p.to = Some(Target {
            session_id: Some(sid.into()),
            term_id: None,
            harness: String::new(),
            cwd_basename: String::new(),
        });
        l.append(p).unwrap();
    }

    fn undo_row(l: &DispatchLedger, at: i64, sid: &str, from: Actor) {
        let mut p = NewRow::new(at, Kind::Policy, from);
        p.consent = Consent::Free;
        p.reason = Some(STOP_LIFT_UNDONE.into());
        p.to = Some(Target {
            session_id: Some(sid.into()),
            term_id: None,
            harness: String::new(),
            cwd_basename: String::new(),
        });
        l.append(p).unwrap();
    }

    #[test]
    fn an_undone_lift_leaves_the_session_stopped_until_a_newer_lift() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        let first = bound_start(&l, 1, "a", "b");
        stop_row(&l, 2, &first.id);
        lift_row(&l, 3, "b", operator());
        assert!(stopped(&l).is_empty());
        // An agent's undo row means nothing.
        undo_row(&l, 4, "b", session("a"));
        assert!(stopped(&l).is_empty(), "only the operator undoes a lift");
        // An undo of another session means nothing.
        undo_row(&l, 5, "zzz", operator());
        assert!(stopped(&l).is_empty());
        // The operator's undo for this session restores the stop.
        undo_row(&l, 6, "b", operator());
        assert_eq!(stopped(&l), ["b"]);
        // A newer lift (a later accepted resume) clears it again.
        lift_row(&l, 7, "b", operator());
        assert!(stopped(&l).is_empty());
    }

    fn stopped(l: &DispatchLedger) -> Vec<String> {
        let mut v: Vec<String> = stopped_sessions(&l.read_rows().unwrap())
            .into_iter()
            .collect();
        v.sort();
        v
    }

    #[test]
    fn an_operator_stop_lift_clears_the_chain_member_and_below_until_a_newer_stop() {
        let tmp = tempfile::tempdir().unwrap();
        let l = DispatchLedger::open(&paths(tmp.path())).unwrap();
        let first = bound_start(&l, 1, "a", "b");
        bound_start(&l, 3, "b", "c");
        // A lift before any stop does nothing.
        lift_row(&l, 4, "b", operator());
        stop_row(&l, 5, &first.id);
        assert_eq!(stopped(&l), ["b", "c"], "a lift older than the stop");
        // A lift of an unrelated id does nothing.
        lift_row(&l, 6, "zzz", operator());
        assert_eq!(stopped(&l), ["b", "c"]);
        // A non-operator policy row never lifts.
        lift_row(&l, 7, "b", session("a"));
        assert_eq!(stopped(&l), ["b", "c"], "an agent cannot lift");
        // The operator's lift clears the member and its descendants.
        lift_row(&l, 8, "b", operator());
        assert!(stopped(&l).is_empty());
        // A stop minted after the lift stops again.
        stop_row(&l, 9, &first.id);
        assert_eq!(stopped(&l), ["b", "c"]);
        // Lifting a descendant only clears that branch.
        lift_row(&l, 10, "c", operator());
        assert_eq!(stopped(&l), ["b"]);
    }

    // -- never scored -------------------------------------------------------

    // invariant:6 dispatch-never-scored
    // Dispatch rows are SURFACED, NEVER SCORED. Same shape as the session-evidence
    // guard in `sessions::checks`, kept here so this module owns its own pin.
    #[test]
    fn no_ranking_module_reads_dispatch() {
        const RANKERS: &[(&str, &str)] = &[
            ("memory.rs", include_str!("memory.rs")),
            ("fusion.rs", include_str!("fusion.rs")),
            ("resurface.rs", include_str!("resurface.rs")),
            ("triage.rs", include_str!("triage.rs")),
            ("query.rs", include_str!("query.rs")),
            ("sessions/projects.rs", include_str!("sessions/projects.rs")),
        ];
        for (name, src) in RANKERS {
            for needle in [
                "dispatch::",
                "kb-dispatch",
                "DispatchLedger",
                "derive_state",
                "kb_core::dispatch",
            ] {
                assert!(
                    !src.contains(needle),
                    "{name} names `{needle}` -- dispatch rows are SURFACED, NEVER SCORED (invariant #6 DISPATCH \
                     amendment): they may be rendered beside a row, never folded into a rank, a sort key or a filter"
                );
            }
        }
    }
}
