//! `kb-term-pauses/1` — the append-only ledger of terminal pause facts.
//!
//! One daemon-wide file, `<state>/term-pauses/ledger.jsonl` (plus rotated
//! `ledger.<gen>.jsonl` archives), a member of the invariant-#6 sidecar-ledger
//! family (PAUSE amendment) beside the dispatch ledger:
//!
//! - ONE lock per [`TermPauseLedger`] (callers share one `Arc`); `seq` is
//!   minted under it and is the revision token;
//! - append = one line + `sync_all`; a failed write BURNS its seq;
//! - rows are identity and resume facts only: a terminal id, a harness name,
//!   a session id, a working directory, byte counts, closed words. Never
//!   prompt or transcript text; every free string is scrubbed (the secrets
//!   floor) and capped;
//! - the current paused set, pins, resume immunity and the rate-cap window are
//!   DERIVED by folding ([`Folded`]), never stored;
//! - never indexed; registered in `KbPaths::state_members` (daemon-wide,
//!   persistent), so backup and restore carry it;
//! - a torn final line (a crash mid-append) is skipped by readers.
//!
//! Rotation (at [`ROTATE_ROWS`] rows) archives the current file byte for byte
//! and starts the new one with a folded snapshot: one row per record that
//! still has an effect. The act history (rate-cap window, would-pause count,
//! the last-acts list) is not carried: a rotation forgets at most the last
//! hour of acts, which only makes the policy slightly less cautious once in
//! several months of rows.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::wire::{
    TermDeathMemory, TermEndReason, TermEnded, TermEndedBy, TermPauseAct, TermResume,
    TermResumeUnavailable,
};
use crate::paths::KbPaths;
use crate::session_scrub::{scrub_transcript, ScrubOptions};
use crate::{Error, Result};

/// Wire schema string of the ledger (documents the file; rows carry none).
pub const SCHEMA: &str = "kb-term-pauses/1";
/// Rows in the current file that trigger a rotation.
pub const ROTATE_ROWS: usize = 5000;
/// Most would-pause times the fold remembers.
pub const WOULD_PAUSE_CAP: usize = 500;
/// Cap, in bytes, on every short free string (harness, session id, renderer, why).
pub const FIELD_MAX_BYTES: usize = 256;
/// Cap, in bytes, on a working directory.
pub const CWD_MAX_BYTES: usize = 4096;
/// The act history the fold keeps for the audit list.
pub const LAST_ACTS_CAP: usize = 10;
/// How long the fold remembers policy acts, in seconds (the rate-cap window
/// is one hour; the would-pause count looks seven days back).
const ACT_MEMORY_SECS: i64 = 7 * 86_400;

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// What a row says. Unknown kinds written by a newer binary read back as
/// [`Kind::Unknown`] and are ignored by the fold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A pause was decided (policy) or asked for (operator); it is durable
    /// BEFORE the runner is touched.
    PausePlanned,
    /// The runner paused it.
    Pause,
    /// Dry run: the policy would have paused it.
    WouldPause,
    /// A planned pause was called off (Keep, input, a beat, calm).
    PauseCancelled,
    /// The runner refused or failed the pause; the terminal is still live.
    PauseFailed,
    /// It was resumed (same terminal id).
    Resume,
    /// The row was removed (reap), swept after retention or adopted away.
    Remove,
    /// Pinned: the policy never pauses it.
    Keep,
    /// Unpinned.
    Unkeep,
    /// The runner's exit record was seen (an oom kill, a signal, a failure,
    /// a pause the daemon did not witness, a plain exit).
    EndedSeen,
    #[serde(other)]
    Unknown,
}

/// One stored line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub seq: u64,
    pub at: i64,
    pub kind: Kind,
    pub term: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<TermEndedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<TermEndReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    // The harness session id this terminal hosted (the resume identity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_unix: Option<i64>,
    // What the operator called it, and whether it was pinned to the top of the
    // list. Both live in the holder and go with it, so a resume writes them back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    // When it actually ended, if that differs from `at` (an exit record read later).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freed_bytes_est: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anon_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirty_cwd: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_flushed: Option<bool>,
    // A closed word: a veto, a cancel cause, a failure code. Never free text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    // What armed the policy: `psi`, `swap`, `avail` or `manual` (a closed
    // word). Set on the rows that record a decision; figures below ride along.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psi_full_avg10: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_pct: Option<u64>,
}

impl Row {
    /// A row with only its identity set; `seq` is minted by the append.
    pub fn new(kind: Kind, term: &str, at: i64) -> Self {
        Self {
            seq: 0,
            at,
            kind,
            term: term.to_string(),
            by: None,
            reason: None,
            harness: None,
            cwd: None,
            session_id: None,
            renderer: None,
            started_unix: None,
            label: None,
            pinned: None,
            end_at: None,
            deadline_unix: None,
            idle_secs: None,
            freed_bytes_est: None,
            anon_bytes: None,
            peak_bytes: None,
            swap_bytes: None,
            forced: None,
            exit_status: None,
            dirty_cwd: None,
            capture_flushed: None,
            why: None,
            trigger: None,
            psi_full_avg10: None,
            swap_pct: None,
        }
    }
}

/// The terminal id grammar every kb-side id obeys: `^[a-z0-9]{1,32}$`.
pub fn is_valid_term(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Scrub one free string with the secrets floor; refuse (never truncate)
/// over `cap` on the raw offer AND the stored form.
fn field(raw: &str, cap: usize) -> Result<String> {
    if raw.len() > cap {
        return Err(Error::BadRequest("field-too-long".into()));
    }
    if raw.chars().any(char::is_control) {
        return Err(Error::BadRequest("field-has-control-character".into()));
    }
    let (clean, _) = scrub_transcript(raw, &ScrubOptions::secrets_only());
    if clean.len() > cap {
        return Err(Error::BadRequest("field-too-long".into()));
    }
    Ok(clean)
}

fn opt_field(raw: Option<String>, cap: usize) -> Result<Option<String>> {
    raw.as_deref().map(|s| field(s, cap)).transpose()
}

/// Validate and scrub a row (everything fallible and lock-free).
fn clean(mut row: Row) -> Result<Row> {
    if !is_valid_term(&row.term) {
        return Err(Error::BadRequest("invalid-term-id".into()));
    }
    row.harness = opt_field(row.harness.take(), FIELD_MAX_BYTES)?;
    row.session_id = opt_field(row.session_id.take(), FIELD_MAX_BYTES)?;
    row.renderer = opt_field(row.renderer.take(), FIELD_MAX_BYTES)?;
    row.label = opt_field(row.label.take(), FIELD_MAX_BYTES)?;
    row.why = opt_field(row.why.take(), FIELD_MAX_BYTES)?;
    row.trigger = opt_field(row.trigger.take(), FIELD_MAX_BYTES)?;
    row.cwd = opt_field(row.cwd.take(), CWD_MAX_BYTES)?;
    Ok(row)
}

/// Whether [`TermPauseLedger::append`] would take the row: a folder may hold a
/// line break, and such a row is refused whole.
pub fn is_recordable(row: &Row) -> bool {
    clean(row.clone()).is_ok()
}

// ---------------------------------------------------------------------------
// The fold
// ---------------------------------------------------------------------------

/// Where a terminal stands, as far as the ledger knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Running (or never paused); the record may only carry a pin or the
    /// resume clock.
    Live,
    /// A pause is decided (the warning window, or the runner is working).
    Planned,
    /// Paused by this daemon (policy or operator).
    Paused,
    /// Ended some other way (an oom kill, a signal, a failure, an exit).
    Ended,
}

/// The folded state of one terminal id.
#[derive(Debug, Clone, PartialEq)]
pub struct TermRecord {
    pub term: String,
    pub phase: Phase,
    pub keep: bool,
    pub harness: Option<String>,
    pub cwd: Option<String>,
    pub session_id: Option<String>,
    pub renderer: Option<String>,
    pub started_unix: Option<i64>,
    pub label: Option<String>,
    pub pinned: Option<bool>,
    pub reason: Option<TermEndReason>,
    pub by: Option<TermEndedBy>,
    // When the current phase began (the pause or the end).
    pub at: i64,
    pub deadline_unix: Option<i64>,
    pub idle_secs: Option<u64>,
    pub freed_bytes_est: Option<u64>,
    pub forced: Option<bool>,
    pub exit_status: Option<i32>,
    pub dirty_cwd: Option<bool>,
    pub capture_flushed: Option<bool>,
    pub memory: TermDeathMemory,
    pub resumed_at: Option<i64>,
    // When the runner last refused a pause the policy asked for.
    pub refused_at: Option<i64>,
    pub why: Option<String>,
    // The last row that touched it.
    pub touched_at: i64,
}

impl TermRecord {
    fn new(term: &str, at: i64) -> Self {
        Self {
            term: term.to_string(),
            phase: Phase::Live,
            keep: false,
            harness: None,
            cwd: None,
            session_id: None,
            renderer: None,
            started_unix: None,
            label: None,
            pinned: None,
            reason: None,
            by: None,
            at,
            deadline_unix: None,
            idle_secs: None,
            freed_bytes_est: None,
            forced: None,
            exit_status: None,
            dirty_cwd: None,
            capture_flushed: None,
            memory: TermDeathMemory::default(),
            resumed_at: None,
            refused_at: None,
            why: None,
            touched_at: at,
        }
    }

    /// The row's identity facts replace the record's where present.
    fn merge_identity(&mut self, row: &Row) {
        if row.harness.is_some() {
            self.harness = row.harness.clone();
        }
        if row.cwd.is_some() {
            self.cwd = row.cwd.clone();
        }
        if row.session_id.is_some() {
            self.session_id = row.session_id.clone();
        }
        if row.renderer.is_some() {
            self.renderer = row.renderer.clone();
        }
        if row.started_unix.is_some() {
            self.started_unix = row.started_unix;
        }
        if row.label.is_some() {
            self.label = row.label.clone();
        }
        if row.pinned.is_some() {
            self.pinned = row.pinned;
        }
    }

    fn merge_facts(&mut self, row: &Row) {
        if row.idle_secs.is_some() {
            self.idle_secs = row.idle_secs;
        }
        if row.freed_bytes_est.is_some() {
            self.freed_bytes_est = row.freed_bytes_est;
        }
        if row.forced.is_some() {
            self.forced = row.forced;
        }
        if row.exit_status.is_some() {
            self.exit_status = row.exit_status;
        }
        if row.dirty_cwd.is_some() {
            self.dirty_cwd = row.dirty_cwd;
        }
        if row.capture_flushed.is_some() {
            self.capture_flushed = row.capture_flushed;
        }
        if row.peak_bytes.is_some() {
            self.memory.peak_bytes = row.peak_bytes;
        }
        if row.anon_bytes.is_some() {
            self.memory.anon_bytes = row.anon_bytes;
        }
        if row.swap_bytes.is_some() {
            self.memory.swap_bytes = row.swap_bytes;
        }
    }

    /// Paused or ended: a row the hub shows as "not running".
    pub fn is_ended(&self) -> bool {
        matches!(self.phase, Phase::Paused | Phase::Ended)
    }

    /// Whether and how it can come back (a fact about the record; the
    /// working directory is only known to exist at launch time).
    pub fn resume(&self) -> TermResume {
        resume_facts(
            self.harness.as_deref(),
            self.session_id.as_deref(),
            self.cwd.as_deref(),
            self.renderer.as_deref(),
            self.is_ended(),
        )
    }

    /// The wire facts of an ended or paused record; `None` while live.
    pub fn ended_wire(&self) -> Option<TermEnded> {
        if !self.is_ended() {
            return None;
        }
        let memory = self.memory;
        let has_memory = memory.peak_bytes.is_some()
            || memory.anon_bytes.is_some()
            || memory.swap_bytes.is_some();
        Some(TermEnded {
            reason: self.reason.unwrap_or(TermEndReason::Unknown),
            by: self.by.unwrap_or(TermEndedBy::Unknown),
            at_unix: self.at,
            exit_status: self.exit_status,
            forced: self.forced,
            memory: has_memory.then_some(memory),
            freed_bytes_est: self.freed_bytes_est,
            idle_secs: self.idle_secs,
            capture_flushed: self.capture_flushed,
            dirty_cwd: self.dirty_cwd,
            resume: self.resume(),
        })
    }
}

/// Whether and how a terminal with these facts can come back. The one rule
/// behind [`TermRecord::resume`] and the daemon's rows built from a runner
/// exit record alone. A tool nobody recorded is not one that cannot resume:
/// what is missing then is the session.
pub fn resume_facts(
    harness: Option<&str>,
    session_id: Option<&str>,
    cwd: Option<&str>,
    renderer: Option<&str>,
    ended: bool,
) -> TermResume {
    let harness = harness.unwrap_or_default().to_string();
    let unavailable = if harness.is_empty() {
        Some(TermResumeUnavailable::NoSid)
    } else if !crate::sessions::HARNESSES.contains(&harness.as_str()) {
        Some(TermResumeUnavailable::HarnessUnsupported)
    } else {
        match session_id {
            None => Some(TermResumeUnavailable::NoSid),
            Some(s) if !crate::sessions::resume::is_plain_token(s) => {
                Some(TermResumeUnavailable::SidUnverified)
            }
            Some(_) => None,
        }
    };
    TermResume {
        available: unavailable.is_none() && ended,
        unavailable,
        harness,
        cwd: cwd.map(str::to_string),
        renderer: renderer.map(str::to_string),
        resume_sid: session_id.map(str::to_string),
    }
}

/// Everything the rows say, folded. Cheap to clone (a few hundred records at
/// most; retention bounds it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Folded {
    records: BTreeMap<String, TermRecord>,
    // `term -> when it was removed`, so a late exit record never resurrects it.
    removed: BTreeMap<String, i64>,
    // Unix times of policy acts (pauses and would-pauses), oldest first.
    policy_acts: VecDeque<i64>,
    would_pause: VecDeque<i64>,
    last_acts: VecDeque<TermPauseAct>,
}

impl Folded {
    /// Fold one row in (rows must arrive in file order).
    pub fn apply(&mut self, row: &Row) {
        let t = row.term.as_str();
        match row.kind {
            Kind::PausePlanned => {
                let r = self.rec(t, row.at);
                r.merge_identity(row);
                r.phase = Phase::Planned;
                r.reason = row.reason;
                r.by = row.by;
                r.at = row.at;
                r.deadline_unix = row.deadline_unix;
                r.idle_secs = row.idle_secs;
                r.why = None;
            }
            Kind::Pause => {
                let r = self.rec(t, row.at);
                r.merge_identity(row);
                r.merge_facts(row);
                r.phase = Phase::Paused;
                r.reason = Some(row.reason.unwrap_or(TermEndReason::PausedMemory));
                r.by = row.by.or(r.by);
                r.at = row.at;
                r.deadline_unix = None;
                r.why = None;
                if row.by == Some(TermEndedBy::Policy) {
                    self.policy_acts.push_back(row.at);
                }
                self.note_act(row, "pause");
            }
            Kind::WouldPause => {
                self.policy_acts.push_back(row.at);
                self.would_pause.push_back(row.at);
                while self.would_pause.len() > WOULD_PAUSE_CAP {
                    self.would_pause.pop_front();
                }
                self.note_act(row, "would_pause");
            }
            Kind::PauseCancelled | Kind::PauseFailed => {
                let r = self.rec(t, row.at);
                if r.phase == Phase::Planned {
                    r.phase = Phase::Live;
                    r.deadline_unix = None;
                    r.reason = None;
                    r.by = None;
                }
                r.why = row.why.clone();
                if row.kind == Kind::PauseFailed && row.by == Some(TermEndedBy::Policy) {
                    r.refused_at = Some(row.at);
                }
                self.note_act(
                    row,
                    if row.kind == Kind::PauseCancelled {
                        "pause_cancelled"
                    } else {
                        "pause_failed"
                    },
                );
            }
            Kind::Resume => {
                let r = self.rec(t, row.at);
                r.phase = Phase::Live;
                r.resumed_at = Some(row.at);
                r.deadline_unix = None;
                r.reason = None;
                r.by = None;
                self.removed.remove(t);
                self.note_act(row, "resume");
            }
            Kind::Remove => {
                self.records.remove(t);
                self.removed.insert(t.to_string(), row.at);
            }
            Kind::Keep | Kind::Unkeep => {
                let keep = row.kind == Kind::Keep;
                let r = self.rec(t, row.at);
                r.keep = keep;
                // A person renamed it while nothing held it.
                if row.label.is_some() {
                    r.label = row.label.clone();
                }
            }
            Kind::EndedSeen => {
                let end_at = row.end_at.unwrap_or(row.at);
                if self
                    .removed
                    .get(t)
                    .is_some_and(|&removed| removed >= end_at)
                {
                    return;
                }
                let r = self.rec(t, row.at);
                if r.resumed_at.is_some_and(|resumed| end_at <= resumed) {
                    return;
                }
                if matches!(r.phase, Phase::Paused | Phase::Ended) {
                    // The first record of an end wins; a later one for the
                    // same end only adds the facts the first lacked.
                    if end_at.abs_diff(r.at) <= 5 || r.reason.is_some_and(|x| x.is_pause()) {
                        let (peak, anon, swap) = (
                            r.memory.peak_bytes,
                            r.memory.anon_bytes,
                            r.memory.swap_bytes,
                        );
                        r.merge_facts(row);
                        r.memory.peak_bytes = peak.or(r.memory.peak_bytes);
                        r.memory.anon_bytes = anon.or(r.memory.anon_bytes);
                        r.memory.swap_bytes = swap.or(r.memory.swap_bytes);
                        return;
                    }
                }
                r.merge_identity(row);
                r.merge_facts(row);
                r.phase = if row.reason.is_some_and(|x| x.is_pause()) {
                    Phase::Paused
                } else {
                    Phase::Ended
                };
                r.reason = Some(row.reason.unwrap_or(TermEndReason::Unknown));
                r.by = Some(row.by.unwrap_or(TermEndedBy::Unknown));
                r.at = end_at;
                r.deadline_unix = None;
                r.why = None;
            }
            Kind::Unknown => {}
        }
        // Forget acts older than the longest window anyone reads.
        let horizon = row.at - ACT_MEMORY_SECS;
        while self.policy_acts.front().is_some_and(|&a| a < horizon) {
            self.policy_acts.pop_front();
        }
        while self.would_pause.front().is_some_and(|&a| a < horizon) {
            self.would_pause.pop_front();
        }
        if let Some(r) = self.records.get_mut(t) {
            r.touched_at = row.at;
        }
    }

    fn rec(&mut self, term: &str, at: i64) -> &mut TermRecord {
        self.records
            .entry(term.to_string())
            .or_insert_with(|| TermRecord::new(term, at))
    }

    fn note_act(&mut self, row: &Row, kind: &str) {
        self.last_acts.push_back(TermPauseAct {
            at_unix: row.at,
            term: row.term.clone(),
            kind: kind.to_string(),
            by: row.by.unwrap_or(TermEndedBy::Unknown),
            idle_secs: row.idle_secs,
            freed_bytes_est: row.freed_bytes_est,
        });
        while self.last_acts.len() > LAST_ACTS_CAP {
            self.last_acts.pop_front();
        }
    }

    /// The record of `term`, if the ledger has one.
    pub fn get(&self, term: &str) -> Option<&TermRecord> {
        self.records.get(term)
    }

    /// Every record, by terminal id.
    pub fn records(&self) -> impl Iterator<Item = &TermRecord> {
        self.records.values()
    }

    /// The pinned terminals.
    pub fn is_kept(&self, term: &str) -> bool {
        self.records.get(term).is_some_and(|r| r.keep)
    }

    /// The record that hosted harness session `sid`, newest first.
    pub fn by_session(&self, sid: &str) -> Option<&TermRecord> {
        self.records
            .values()
            .filter(|r| r.session_id.as_deref() == Some(sid))
            .max_by_key(|r| (r.touched_at, r.at))
    }

    /// When `term` was removed, if it was.
    pub fn removed_at(&self, term: &str) -> Option<i64> {
        self.removed.get(term).copied()
    }

    /// Unix times of the policy's acts (pauses and would-pauses) inside the
    /// last `window_secs` before `now`: the rate cap's input.
    pub fn recent_policy_acts(&self, now: i64, window_secs: i64) -> Vec<i64> {
        self.policy_acts
            .iter()
            .copied()
            .filter(|&a| now - a < window_secs)
            .collect()
    }

    /// Would-pause rows in the last seven days.
    pub fn would_pause_7d(&self, now: i64) -> u64 {
        self.would_pause
            .iter()
            .filter(|&&a| now - a < ACT_MEMORY_SECS)
            .count() as u64
    }

    /// The most recent acts, newest first.
    pub fn last_acts(&self) -> Vec<TermPauseAct> {
        self.last_acts.iter().rev().cloned().collect()
    }

    /// Ids to sweep after retention: paused or ended records older than
    /// `retention_secs`, and bare records (a pin, a resume clock) that nothing
    /// has touched for that long and whose terminal is not in `live`.
    pub fn expired(
        &self,
        now: i64,
        retention_secs: i64,
        live: &std::collections::HashSet<String>,
    ) -> Vec<String> {
        self.records
            .values()
            .filter(|r| match r.phase {
                Phase::Paused | Phase::Ended => now - r.at >= retention_secs,
                Phase::Live => !live.contains(&r.term) && now - r.touched_at >= retention_secs,
                Phase::Planned => false,
            })
            .map(|r| r.term.clone())
            .collect()
    }

    /// Snapshot rows for a rotation: one per record or tombstone that still
    /// has an effect, oldest first, `seq` unset.
    fn snapshot_rows(&self, now: i64, retention_secs: i64) -> Vec<Row> {
        let mut rows = Vec::new();
        for r in self.records.values() {
            let mut base = Row::new(Kind::Unknown, &r.term, r.at);
            base.harness = r.harness.clone();
            base.cwd = r.cwd.clone();
            base.session_id = r.session_id.clone();
            base.renderer = r.renderer.clone();
            base.started_unix = r.started_unix;
            base.label = r.label.clone();
            base.pinned = r.pinned;
            match r.phase {
                Phase::Planned | Phase::Paused | Phase::Ended => {
                    let mut row = base.clone();
                    row.kind = match r.phase {
                        Phase::Planned => Kind::PausePlanned,
                        Phase::Paused => Kind::Pause,
                        _ => Kind::EndedSeen,
                    };
                    row.reason = r.reason;
                    row.by = r.by;
                    row.deadline_unix = r.deadline_unix;
                    row.idle_secs = r.idle_secs;
                    row.freed_bytes_est = r.freed_bytes_est;
                    row.forced = r.forced;
                    row.exit_status = r.exit_status;
                    row.dirty_cwd = r.dirty_cwd;
                    row.capture_flushed = r.capture_flushed;
                    row.peak_bytes = r.memory.peak_bytes;
                    row.anon_bytes = r.memory.anon_bytes;
                    row.swap_bytes = r.memory.swap_bytes;
                    if r.phase == Phase::Ended {
                        // The row is dated when it was last touched, so the
                        // refold sees the same `touched_at`; the end keeps its
                        // own time.
                        row.end_at = Some(r.at);
                        row.at = r.touched_at;
                    }
                    rows.push(row);
                }
                Phase::Live => {
                    if let Some(at) = r.resumed_at {
                        let mut row = base.clone();
                        row.kind = Kind::Resume;
                        row.at = at;
                        rows.push(row);
                    }
                }
            }
            if r.keep {
                rows.push(Row::new(Kind::Keep, &r.term, r.touched_at));
            }
        }
        for (term, &at) in &self.removed {
            if now - at < retention_secs {
                rows.push(Row::new(Kind::Remove, term, at));
            }
        }
        rows.sort_by_key(|r| r.at);
        rows
    }
}

// ---------------------------------------------------------------------------
// The ledger
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Inner {
    next_seq: u64,
    generation: u32,
    tail_clean: bool,
    rows_in_file: usize,
    folded: Folded,
}

/// The `kb-term-pauses/1` ledger of one daemon. Blocking API: async callers
/// go through `spawn_blocking`. Callers share one instance (`Arc`), so there
/// is exactly one lock.
#[derive(Debug)]
pub struct TermPauseLedger {
    paths: KbPaths,
    rotate_rows: usize,
    inner: Mutex<Inner>,
}

fn archive_generation(name: &str) -> Option<u32> {
    let mid = name.strip_prefix("ledger.")?.strip_suffix(".jsonl")?;
    if mid.is_empty() || !mid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    mid.parse().ok()
}

/// Parse every line that is a row; skip the rest (a torn tail, a line written
/// by something else). Also returns the largest `seq` seen in any line,
/// parseable or not, so a fragment's seq is never minted again.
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

fn encode(row: &Row) -> Result<String> {
    let mut line = serde_json::to_string(row)
        .map_err(|e| Error::BadRequest(format!("term-pause-row-encode: {e}")))?;
    line.push('\n');
    Ok(line)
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

/// Put `bytes` at `path` in one step, on disk before the rename.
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
        tracing::debug!(error = %e, "term-pauses dir fsync after a rotation failed");
    }
    Ok(())
}

impl TermPauseLedger {
    /// Open at the daemon's state dir. Creates nothing until the first append.
    pub fn open(paths: &KbPaths) -> Result<Self> {
        Self::open_with(paths, ROTATE_ROWS)
    }

    /// [`open`](Self::open) with the rotation threshold as a parameter.
    pub fn open_with(paths: &KbPaths, rotate_rows: usize) -> Result<Self> {
        let current = read_text(&paths.term_pauses_ledger_file())?;
        let (rows, cur_hint) = parse_lines(&current);
        let mut folded = Folded::default();
        for row in &rows {
            folded.apply(row);
        }
        let mut newest_archive = 0u32;
        if let Ok(rd) = std::fs::read_dir(paths.term_pauses_dir()) {
            for ent in rd.flatten() {
                if let Some(g) = ent.file_name().to_str().and_then(archive_generation) {
                    newest_archive = newest_archive.max(g);
                }
            }
        }
        let mut head = cur_hint;
        if newest_archive > 0 {
            let text = read_text(&paths.term_pauses_archive_file(newest_archive))?;
            head = head.max(parse_lines(&text).1);
        }
        Ok(Self {
            paths: paths.clone(),
            rotate_rows: rotate_rows.max(1),
            inner: Mutex::new(Inner {
                next_seq: head + 1,
                generation: newest_archive + 1,
                tail_clean: current.is_empty() || current.ends_with('\n'),
                rows_in_file: rows.len(),
                folded,
            }),
        })
    }

    /// Append one row: validates and scrubs it, mints `seq` under the lock,
    /// writes one line and fsyncs, folds it. Returns the stored row. On `Err`
    /// the caller must not proceed with the act the row announces. A seq
    /// whose bytes may have landed is BURNED, never reused.
    pub fn append(&self, row: Row) -> Result<Row> {
        let mut row = clean(row)?;
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        std::fs::create_dir_all(self.paths.term_pauses_dir())?;
        let cur = self.paths.term_pauses_ledger_file();
        if inner.rows_in_file >= self.rotate_rows {
            self.rotate(&mut inner, row.at)?;
        }
        let seq = inner.next_seq;
        row.seq = seq;
        let line = encode(&row)?;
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
        let write = (|| -> std::io::Result<()> {
            if !inner.tail_clean {
                f.write_all(b"\n")?;
            }
            f.write_all(line.as_bytes())?;
            f.sync_all()
        })();
        match write {
            Ok(()) => {
                inner.tail_clean = true;
                inner.next_seq = seq + 1;
                inner.rows_in_file += 1;
                inner.folded.apply(&row);
                Ok(row)
            }
            Err(e) => {
                inner.tail_clean = false;
                inner.next_seq = seq + 1;
                Err(e.into())
            }
        }
    }

    /// End the current generation: archive it byte for byte, then start the
    /// new file with the folded snapshot.
    fn rotate(&self, inner: &mut Inner, now: i64) -> Result<()> {
        let cur = self.paths.term_pauses_ledger_file();
        let old = std::fs::read(&cur)?;
        place(&self.paths.term_pauses_archive_file(inner.generation), &old)?;
        let retention = 14 * 86_400;
        let mut begin = String::new();
        let mut seq = inner.next_seq;
        let rows = inner.folded.snapshot_rows(now, retention);
        let count = rows.len();
        for mut row in rows {
            row.seq = seq;
            seq += 1;
            begin.push_str(&encode(&row)?);
        }
        place(&cur, begin.as_bytes())?;
        inner.next_seq = seq;
        inner.generation += 1;
        inner.rows_in_file = count;
        inner.tail_clean = true;
        Ok(())
    }

    /// A copy of the folded view. Short lock, no IO.
    pub fn view(&self) -> Folded {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .folded
            .clone()
    }

    /// Run `f` over the folded view under the lock (keep it short; no IO).
    pub fn with_view<R>(&self, f: impl FnOnce(&Folded) -> R) -> R {
        let g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        f(&g.folded)
    }

    /// Every readable row of the CURRENT generation, in file order.
    pub fn read_rows(&self) -> Result<Vec<Row>> {
        Ok(parse_lines(&read_text(&self.paths.term_pauses_ledger_file())?).0)
    }

    /// The path of the current ledger file.
    pub fn ledger_path(&self) -> PathBuf {
        self.paths.term_pauses_ledger_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(tmp: &std::path::Path) -> KbPaths {
        KbPaths::rooted_at(tmp, "pause")
    }

    fn planned(term: &str, at: i64, by: TermEndedBy) -> Row {
        let mut r = Row::new(Kind::PausePlanned, term, at);
        r.by = Some(by);
        r.reason = Some(if by == TermEndedBy::Policy {
            TermEndReason::PausedMemory
        } else {
            TermEndReason::PausedManual
        });
        r.harness = Some("claude".into());
        r.cwd = Some("/work/proj".into());
        r.session_id = Some("sess-1".into());
        r.deadline_unix = Some(at + 20);
        r.idle_secs = Some(4000);
        r
    }

    fn pause(term: &str, at: i64, by: TermEndedBy) -> Row {
        let mut r = planned(term, at, by);
        r.kind = Kind::Pause;
        r.deadline_unix = None;
        r.freed_bytes_est = Some(4 << 30);
        r.forced = Some(false);
        r
    }

    #[test]
    fn fold_follows_plan_pause_resume_remove() {
        let mut f = Folded::default();
        f.apply(&planned("t1", 100, TermEndedBy::Policy));
        let r = f.get("t1").unwrap();
        assert_eq!(r.phase, Phase::Planned);
        assert_eq!(r.deadline_unix, Some(120));
        f.apply(&pause("t1", 125, TermEndedBy::Policy));
        let r = f.get("t1").unwrap();
        assert_eq!(r.phase, Phase::Paused);
        assert!(r.is_ended());
        let w = r.ended_wire().unwrap();
        assert_eq!(w.reason, TermEndReason::PausedMemory);
        assert_eq!(w.by, TermEndedBy::Policy);
        assert_eq!(w.freed_bytes_est, Some(4 << 30));
        assert!(w.resume.available);
        assert_eq!(w.resume.resume_sid.as_deref(), Some("sess-1"));
        assert_eq!(f.by_session("sess-1").unwrap().term, "t1");

        f.apply(&Row::new(Kind::Resume, "t1", 500));
        let r = f.get("t1").unwrap();
        assert_eq!(r.phase, Phase::Live);
        assert_eq!(r.resumed_at, Some(500));
        assert!(r.ended_wire().is_none());

        f.apply(&Row::new(Kind::Remove, "t1", 600));
        assert!(f.get("t1").is_none());
        assert_eq!(f.removed_at("t1"), Some(600));
    }

    #[test]
    fn a_cancelled_or_failed_plan_returns_to_live_and_a_late_pause_wins() {
        let mut f = Folded::default();
        f.apply(&planned("t1", 100, TermEndedBy::Policy));
        let mut c = Row::new(Kind::PauseCancelled, "t1", 105);
        c.why = Some("keep".into());
        f.apply(&c);
        assert_eq!(f.get("t1").unwrap().phase, Phase::Live);
        assert_eq!(f.get("t1").unwrap().why.as_deref(), Some("keep"));
        f.apply(&planned("t1", 200, TermEndedBy::Operator));
        f.apply(&Row::new(Kind::PauseFailed, "t1", 201));
        assert_eq!(f.get("t1").unwrap().phase, Phase::Live);
        // A cancel does not undo a pause that already happened.
        f.apply(&pause("t1", 300, TermEndedBy::Operator));
        f.apply(&Row::new(Kind::PauseCancelled, "t1", 301));
        assert_eq!(f.get("t1").unwrap().phase, Phase::Paused);
    }

    #[test]
    fn only_a_refused_policy_pause_is_remembered_and_it_survives_a_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let l = TermPauseLedger::open(&paths).unwrap();
        for (term, kind, by) in [
            ("op", Kind::PauseFailed, TermEndedBy::Operator),
            ("cancelled", Kind::PauseCancelled, TermEndedBy::Policy),
            ("refused", Kind::PauseFailed, TermEndedBy::Policy),
        ] {
            l.append(planned(term, 100, by)).unwrap();
            let mut row = Row::new(kind, term, 125);
            row.by = Some(by);
            l.append(row).unwrap();
        }
        let v = TermPauseLedger::open(&paths).unwrap().view();
        assert_eq!(v.get("op").unwrap().refused_at, None);
        assert_eq!(v.get("cancelled").unwrap().refused_at, None);
        assert_eq!(v.get("refused").unwrap().refused_at, Some(125));
    }

    #[test]
    fn keep_and_unkeep_make_a_pin_and_a_remove_drops_it() {
        let mut f = Folded::default();
        f.apply(&Row::new(Kind::Keep, "t1", 10));
        assert!(f.is_kept("t1"));
        assert_eq!(f.get("t1").unwrap().phase, Phase::Live);
        let mut renamed = Row::new(Kind::Unkeep, "t1", 11);
        renamed.label = Some("Garden plan".into());
        f.apply(&renamed);
        assert_eq!(f.get("t1").unwrap().label.as_deref(), Some("Garden plan"));
        f.apply(&Row::new(Kind::Unkeep, "t1", 11));
        assert_eq!(f.get("t1").unwrap().label.as_deref(), Some("Garden plan"));
        assert!(!f.is_kept("t1"));
        f.apply(&Row::new(Kind::Keep, "t1", 12));
        f.apply(&Row::new(Kind::Remove, "t1", 13));
        assert!(!f.is_kept("t1"), "a pin dies with the term row");
    }

    #[test]
    fn the_first_exit_record_wins_and_a_late_one_only_adds_facts() {
        let mut f = Folded::default();
        // A memory pause (the policy's), so its reason is `paused_memory`.
        f.apply(&pause("t1", 100, TermEndedBy::Policy));
        let mut seen = Row::new(Kind::EndedSeen, "t1", 130);
        seen.end_at = Some(102);
        seen.reason = Some(TermEndReason::OomKill);
        seen.by = Some(TermEndedBy::Host);
        seen.dirty_cwd = Some(true);
        seen.peak_bytes = Some(7);
        f.apply(&seen);
        let r = f.get("t1").unwrap();
        assert_eq!(
            r.reason,
            Some(TermEndReason::PausedMemory),
            "the pause stays the cause"
        );
        assert_eq!(r.dirty_cwd, Some(true), "but its facts are enriched");
        assert_eq!(r.memory.peak_bytes, Some(7));
    }

    #[test]
    fn an_oom_record_makes_an_ended_row_and_a_planned_pause_yields_to_the_runner_record() {
        let mut f = Folded::default();
        let mut seen = Row::new(Kind::EndedSeen, "t9", 500);
        seen.end_at = Some(490);
        seen.reason = Some(TermEndReason::OomKill);
        seen.by = Some(TermEndedBy::Host);
        seen.harness = Some("omp".into());
        seen.session_id = Some("s9".into());
        f.apply(&seen);
        let r = f.get("t9").unwrap();
        assert_eq!(r.phase, Phase::Ended);
        assert_eq!(r.at, 490);
        let w = r.ended_wire().unwrap();
        assert_eq!(w.reason, TermEndReason::OomKill);
        assert!(w.resume.available);

        f.apply(&planned("t8", 100, TermEndedBy::Policy));
        let mut oom = Row::new(Kind::EndedSeen, "t8", 110);
        oom.end_at = Some(108);
        oom.reason = Some(TermEndReason::OomKill);
        f.apply(&oom);
        let r = f.get("t8").unwrap();
        assert_eq!(r.phase, Phase::Ended);
        assert_eq!(r.reason, Some(TermEndReason::OomKill));
        assert_eq!(
            r.harness.as_deref(),
            Some("claude"),
            "the planned identity is kept"
        );
    }

    #[test]
    fn an_exit_record_older_than_a_resume_or_a_remove_is_ignored() {
        let mut f = Folded::default();
        f.apply(&pause("t1", 100, TermEndedBy::Policy));
        f.apply(&Row::new(Kind::Resume, "t1", 400));
        let mut old = Row::new(Kind::EndedSeen, "t1", 410);
        old.end_at = Some(101);
        old.reason = Some(TermEndReason::PausedMemory);
        f.apply(&old);
        assert_eq!(f.get("t1").unwrap().phase, Phase::Live);

        f.apply(&Row::new(Kind::Remove, "t1", 500));
        let mut late = Row::new(Kind::EndedSeen, "t1", 510);
        late.end_at = Some(450);
        late.reason = Some(TermEndReason::OomKill);
        f.apply(&late);
        assert!(f.get("t1").is_none(), "a removed row is not resurrected");
        // A later end of the same id (a new life) is a new fact.
        let mut fresh = Row::new(Kind::EndedSeen, "t1", 900);
        fresh.end_at = Some(890);
        fresh.reason = Some(TermEndReason::Exited);
        f.apply(&fresh);
        assert!(f.get("t1").is_some());
    }

    #[test]
    fn resume_availability_is_a_fact_about_the_record() {
        let mut f = Folded::default();
        let mut p = pause("t1", 100, TermEndedBy::Operator);
        p.session_id = None;
        f.apply(&p);
        let w = f.get("t1").unwrap().ended_wire().unwrap();
        assert!(!w.resume.available);
        assert_eq!(w.resume.unavailable, Some(TermResumeUnavailable::NoSid));

        let mut p = pause("t2", 100, TermEndedBy::Operator);
        p.session_id = Some("-rf".into());
        f.apply(&p);
        let w = f.get("t2").unwrap().ended_wire().unwrap();
        assert_eq!(
            w.resume.unavailable,
            Some(TermResumeUnavailable::SidUnverified)
        );

        let mut p = pause("t3", 100, TermEndedBy::Operator);
        p.harness = Some("kimi".into());
        f.apply(&p);
        let w = f.get("t3").unwrap().ended_wire().unwrap();
        assert_eq!(
            w.resume.unavailable,
            Some(TermResumeUnavailable::HarnessUnsupported)
        );

        let mut p = pause("t4", 100, TermEndedBy::Operator);
        p.harness = None;
        p.session_id = None;
        f.apply(&p);
        let w = f.get("t4").unwrap().ended_wire().unwrap();
        assert_eq!(w.resume.unavailable, Some(TermResumeUnavailable::NoSid));
    }

    #[test]
    fn the_rate_window_counts_policy_pauses_and_would_pauses_only() {
        let mut f = Folded::default();
        f.apply(&pause("a", 1000, TermEndedBy::Policy));
        f.apply(&pause("b", 1100, TermEndedBy::Operator));
        let mut w = Row::new(Kind::WouldPause, "c", 1200);
        w.by = Some(TermEndedBy::Policy);
        f.apply(&w);
        assert_eq!(f.recent_policy_acts(1300, 3600), vec![1000, 1200]);
        assert_eq!(f.recent_policy_acts(1000 + 3600, 3600), vec![1200]);
        assert_eq!(f.would_pause_7d(1300), 1);
        assert_eq!(f.would_pause_7d(1200 + 8 * 86_400), 0);
        let acts = f.last_acts();
        assert_eq!(acts[0].kind, "would_pause");
        assert_eq!(acts[2].term, "a");
    }

    #[test]
    fn would_pause_memory_is_capped() {
        let mut f = Folded::default();
        for i in 0..(WOULD_PAUSE_CAP as i64 + 50) {
            let mut w = Row::new(Kind::WouldPause, "c", 1000 + i);
            w.by = Some(TermEndedBy::Policy);
            f.apply(&w);
        }
        assert_eq!(f.would_pause_7d(5000), WOULD_PAUSE_CAP as u64);
        assert!(f.last_acts().len() <= LAST_ACTS_CAP);
    }

    #[test]
    fn expiry_picks_old_ended_rows_and_untouched_bare_records_of_dead_terms() {
        let mut f = Folded::default();
        f.apply(&pause("old", 100, TermEndedBy::Policy));
        f.apply(&pause("new", 10_000, TermEndedBy::Policy));
        f.apply(&Row::new(Kind::Keep, "pin_dead", 100));
        f.apply(&Row::new(Kind::Keep, "pin_live", 100));
        f.apply(&planned("planned", 100, TermEndedBy::Policy));
        let live: std::collections::HashSet<String> =
            ["pin_live".to_string()].into_iter().collect();
        let mut e = f.expired(10_100, 5000, &live);
        e.sort();
        assert_eq!(e, vec!["old".to_string(), "pin_dead".to_string()]);
    }

    #[test]
    fn append_scrubs_validates_and_persists_across_open() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let l = TermPauseLedger::open(&paths).unwrap();
        assert!(!paths.term_pauses_dir().exists(), "open creates nothing");
        let mut r = planned("abc12345", 100, TermEndedBy::Operator);
        r.cwd = Some("/work/proj".into());
        let stored = l.append(r).unwrap();
        assert_eq!(stored.seq, 1);
        assert!(paths.term_pauses_ledger_file().is_file());
        let second = l
            .append(pause("abc12345", 130, TermEndedBy::Operator))
            .unwrap();
        assert_eq!(second.seq, 2);
        assert_eq!(l.view().get("abc12345").unwrap().phase, Phase::Paused);

        let reopened = TermPauseLedger::open(&paths).unwrap();
        assert_eq!(
            reopened.view().get("abc12345").unwrap().phase,
            Phase::Paused
        );
        let third = reopened
            .append(Row::new(Kind::Keep, "abc12345", 140))
            .unwrap();
        assert_eq!(third.seq, 3, "seq continues across a reopen");

        // Validation and the cap.
        assert!(l.append(Row::new(Kind::Keep, "BAD ID", 1)).is_err());
        assert!(l.append(Row::new(Kind::Keep, "", 1)).is_err());
        let mut long = Row::new(Kind::Keep, "t1", 1);
        long.harness = Some("x".repeat(FIELD_MAX_BYTES + 1));
        assert!(l.append(long).is_err());
        let mut ctl = Row::new(Kind::Keep, "t1", 1);
        ctl.session_id = Some("a\nb".into());
        assert!(l.append(ctl).is_err());
    }

    #[test]
    fn a_secret_in_a_free_field_never_reaches_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let l = TermPauseLedger::open(&paths).unwrap();
        let mut r = Row::new(Kind::PausePlanned, "t1", 1);
        r.cwd = Some("/work/ghp_abcdefghijklmnopqrstuvwxyz0123456789ABCD".into());
        l.append(r).unwrap();
        let text = std::fs::read_to_string(paths.term_pauses_ledger_file()).unwrap();
        assert!(
            !text.contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789ABCD"),
            "{text}"
        );
    }

    #[test]
    fn a_torn_tail_is_skipped_its_seq_is_never_reused_and_the_next_row_is_separated() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let l = TermPauseLedger::open(&paths).unwrap();
        l.append(planned("t1", 100, TermEndedBy::Operator)).unwrap();
        l.append(pause("t1", 130, TermEndedBy::Operator)).unwrap();
        drop(l);
        // A crash mid-append: half a line, no newline.
        let mut f = OpenOptions::new()
            .append(true)
            .open(paths.term_pauses_ledger_file())
            .unwrap();
        f.write_all(b"{\"seq\":3,\"at\":200,\"kind\":\"res")
            .unwrap();
        drop(f);
        let l = TermPauseLedger::open(&paths).unwrap();
        assert_eq!(l.read_rows().unwrap().len(), 2, "the fragment is not a row");
        assert_eq!(l.view().get("t1").unwrap().phase, Phase::Paused);
        let next = l.append(Row::new(Kind::Resume, "t1", 300)).unwrap();
        assert_eq!(next.seq, 4, "the fragment's seq 3 is burned");
        let l2 = TermPauseLedger::open(&paths).unwrap();
        assert_eq!(
            l2.read_rows().unwrap().len(),
            3,
            "the new row sits on its own line"
        );
        assert_eq!(l2.view().get("t1").unwrap().phase, Phase::Live);
    }

    #[test]
    fn rotation_archives_whole_and_the_new_file_refolds_to_the_same_state() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let l = TermPauseLedger::open_with(&paths, 6).unwrap();
        l.append(planned("pa", 100, TermEndedBy::Policy)).unwrap();
        l.append(pause("pa", 120, TermEndedBy::Policy)).unwrap();
        l.append(Row::new(Kind::Keep, "kept", 130)).unwrap();
        let mut oom = Row::new(Kind::EndedSeen, "oo", 140);
        oom.end_at = Some(139);
        oom.reason = Some(TermEndReason::OomKill);
        oom.harness = Some("omp".into());
        oom.session_id = Some("s-oo".into());
        oom.label = Some("tests".into());
        oom.pinned = Some(true);
        l.append(oom).unwrap();
        l.append(planned("rs", 150, TermEndedBy::Operator)).unwrap();
        l.append(pause("rs", 160, TermEndedBy::Operator)).unwrap();
        l.append(Row::new(Kind::Resume, "rs", 170)).unwrap();
        l.append(Row::new(Kind::Remove, "gone", 175)).unwrap();
        // Rows 7 and 8 above crossed the threshold: the file rotated.
        assert!(paths.term_pauses_archive_file(1).is_file());
        let archive = std::fs::read_to_string(paths.term_pauses_archive_file(1)).unwrap();
        assert_eq!(
            archive.lines().count(),
            6,
            "the archive is the old file whole"
        );

        let before = l.view();
        let reopened = TermPauseLedger::open_with(&paths, 6).unwrap();
        let after = reopened.view();
        for t in ["pa", "kept", "oo", "rs", "gone"] {
            assert_eq!(before.get(t), after.get(t), "{t}");
        }
        assert_eq!(after.get("pa").unwrap().phase, Phase::Paused);
        assert_eq!(after.get("oo").unwrap().phase, Phase::Ended);
        assert_eq!(after.get("oo").unwrap().label.as_deref(), Some("tests"));
        assert_eq!(after.get("oo").unwrap().pinned, Some(true));
        assert_eq!(after.get("rs").unwrap().resumed_at, Some(170));
        assert!(after.is_kept("kept"));
        assert_eq!(after.removed_at("gone"), Some(175));
        // seq is dense across the rotation and never repeats.
        let next = reopened.append(Row::new(Kind::Keep, "x1", 200)).unwrap();
        let rows = reopened.read_rows().unwrap();
        let mut seqs: Vec<u64> = rows.iter().map(|r| r.seq).collect();
        let n = seqs.len();
        seqs.sort_unstable();
        seqs.dedup();
        assert_eq!(seqs.len(), n);
        assert_eq!(next.seq, *seqs.last().unwrap());
        assert!(next.seq > 8);
    }

    #[test]
    fn unknown_kinds_and_future_fields_read_back_and_are_ignored() {
        let text = "{\"seq\":1,\"at\":5,\"kind\":\"teleport\",\"term\":\"t1\",\"novel\":true}\n\
                    {\"seq\":2,\"at\":6,\"kind\":\"keep\",\"term\":\"t1\"}\n";
        let (rows, hint) = parse_lines(text);
        assert_eq!(rows.len(), 2);
        assert_eq!(hint, 2);
        assert_eq!(rows[0].kind, Kind::Unknown);
        let mut f = Folded::default();
        for r in &rows {
            f.apply(r);
        }
        assert!(f.is_kept("t1"));
    }

    // Pause rows are SURFACED, NEVER SCORED (invariant #11 PAUSE amendment).
    // The daemon-side twin (live_registry.rs and the dispatch modules) lives in
    // kb-server's `pause` module tests.
    #[test]
    fn no_ranking_module_reads_the_pause_ledger() {
        const RANKERS: &[(&str, &str)] = &[
            ("memory.rs", include_str!("../memory.rs")),
            ("fusion.rs", include_str!("../fusion.rs")),
            ("resurface.rs", include_str!("../resurface.rs")),
            ("triage.rs", include_str!("../triage.rs")),
            ("query.rs", include_str!("../query.rs")),
            (
                "sessions/projects.rs",
                include_str!("../sessions/projects.rs"),
            ),
            ("sessions/live.rs", include_str!("../sessions/live.rs")),
        ];
        for (name, src) in RANKERS {
            for needle in [
                "terminal_pause",
                "kb-term-pauses",
                "TermPauseLedger",
                "term-pauses",
            ] {
                assert!(
                    !src.contains(needle),
                    "{name} names `{needle}` -- pause rows are SURFACED, NEVER SCORED (invariants #6 and #11, \
                     PAUSE amendments): derive_state, the registry and every ranking module stay blind to them"
                );
            }
        }
    }
}
