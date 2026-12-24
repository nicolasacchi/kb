//! The guest ACCESS log (`kb-guest-access/1`): one row per admitted call:
//! identity / search / list / read / outline, and the three drop calls (the
//! drops list, the submit and the withdraw), served or refused.
//!
//! It is an operational audit window, not a record of decisions (those are in
//! [`super::acts`]): it is written with `write(2)` and NOT fsynced per row
//! (the server calls [`AccessLog::sync`] on a timer), rotates at a size, keeps
//! the generations younger than the 24 h window plus at least `keep` of them,
//! and says how far back it reaches with
//! [`AccessLog::floor_at`]. A crash can lose about a second of rows.
//!
//! `q` handling is the CALLER's: this module stores what it is given after
//! `clean_field(_, 200)`. A row with `q_len` and no `q` is how a query that
//! the redaction rules would have rewritten (a probe) is recorded.
//!
//! [`Aggregates`] is the pure in-memory rollup behind the board's numbers and
//! the per-day budgets; the daemon rebuilds it from [`AccessLog::scan_since`]
//! at boot and feeds it each new row.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::{
    archive_generations, clean_field, open_append_private, private_dir, read_text, seq_hint,
};
use crate::error::{Error, Result};

const STEM: &str = "access";
/// Rows carry at most this many hit ids.
pub const HIT_IDS_MAX: usize = 20;
/// Seconds in the rolling window.
pub const WINDOW_SECS: i64 = 86_400;

/// Which call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verb {
    Identity,
    Search,
    List,
    Read,
    Outline,
    /// `GET /g/v1/sessions`: the sessions in progress; a call like `list`.
    Sessions,
    /// `GET /g/v1/sessions/{id}`: one session's text. A read: it counts in
    /// `reads`, its session id counts as a distinct document and its bytes
    /// count against the daily bytes.
    Session,
    /// `GET /g/v1/drops`: status polling, in the log and never presence.
    Drops,
    /// `POST /g/v1/drops`: a call, and a refusal when refused; never a read.
    Drop,
    /// `DELETE /g/v1/drops/{id}`: a call, and a refusal when refused; never a
    /// read.
    Withdraw,
    /// A call that names no verb of this surface (an unknown path or method).
    /// It is a call and a refusal in the board's numbers, never a read.
    Unknown,
}

/// One stored row. `seq` is first so a torn fragment still names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessRow {
    pub seq: u64,
    pub at: i64,
    /// The token id.
    pub grant: String,
    pub verb: Verb,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_bytes: Option<u64>,
    pub bytes_out: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q_len: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hits: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_ids: Option<Vec<String>>,
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The client's coarse network ([`super::net_key`]).
    pub net: String,
}

/// A row to append: [`AccessRow`] without its `seq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAccess {
    pub at: i64,
    pub grant: String,
    pub verb: Verb,
    pub kb: Option<String>,
    pub doc: Option<String>,
    pub rel: Option<String>,
    pub rev: Option<String>,
    pub offset: Option<u64>,
    pub limit: Option<u64>,
    pub doc_bytes: Option<u64>,
    pub bytes_out: u64,
    pub q: Option<String>,
    pub q_len: Option<u64>,
    pub hits: Option<u64>,
    pub hit_ids: Option<Vec<String>>,
    pub status: u16,
    pub code: Option<String>,
    pub net: String,
}

impl NewAccess {
    /// A row with only the required fields.
    pub fn new(at: i64, grant: &str, verb: Verb, status: u16, net: &str) -> Self {
        Self {
            at,
            grant: grant.to_string(),
            verb,
            kb: None,
            doc: None,
            rel: None,
            rev: None,
            offset: None,
            limit: None,
            doc_bytes: None,
            bytes_out: 0,
            q: None,
            q_len: None,
            hits: None,
            hit_ids: None,
            status,
            code: None,
            net: net.to_string(),
        }
    }
}

/// Which rows [`AccessLog::page`] returns.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub grant: Option<String>,
    pub verb: Option<Verb>,
    pub kb: Option<String>,
    pub doc: Option<String>,
    /// The hundreds digit of the status: 2, 3, 4 or 5.
    pub status_class: Option<u16>,
}

impl Filter {
    fn matches(&self, r: &AccessRow) -> bool {
        self.grant.as_ref().is_none_or(|g| *g == r.grant)
            && self.verb.is_none_or(|v| v == r.verb)
            && self.kb.as_ref().is_none_or(|k| r.kb.as_ref() == Some(k))
            && self.doc.as_ref().is_none_or(|d| r.doc.as_ref() == Some(d))
            && self.status_class.is_none_or(|c| r.status / 100 == c)
    }
}

/// One page, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub rows: Vec<AccessRow>,
    /// Pass as `before_seq` to get the next (older) page; `None` at the end.
    pub next_before: Option<u64>,
}

#[derive(Debug)]
struct Inner {
    next_seq: u64,
    generation: u32,
    tail_clean: bool,
    len: u64,
    file: Option<std::fs::File>,
}

/// The log of one daemon. Share one instance: one lock.
#[derive(Debug)]
pub struct AccessLog {
    dir: PathBuf,
    rotate_bytes: u64,
    keep: usize,
    inner: Mutex<Inner>,
}

fn parse_lines(text: &str) -> (Vec<AccessRow>, u64) {
    let mut rows = Vec::new();
    let mut hint = 0u64;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<AccessRow>(line) {
            Ok(r) => {
                hint = hint.max(r.seq);
                rows.push(r);
            }
            Err(_) => hint = hint.max(seq_hint(line)),
        }
    }
    (rows, hint)
}

fn opt(s: Option<String>, max: usize) -> Option<String> {
    s.map(|v| clean_field(&v, max)).filter(|v| !v.is_empty())
}

static REGISTRY: super::Registry<AccessLog> = std::sync::OnceLock::new();

impl AccessLog {
    /// Open (creating the directory `0700`). `rotate_bytes` is the size at
    /// which the current file rotates; `keep` is how many rotated
    /// generations are retained at least (an older one is deleted only when
    /// more than `keep` exist AND it is older than the 24 h window).
    ///
    /// ONE INSTANCE PER DIRECTORY: a process-wide registry returns the live
    /// instance of a directory (with ITS settings) while any holder keeps it;
    /// two instances would mint duplicate seqs. Drop every clone to reload.
    pub fn open(dir: &Path, rotate_bytes: u64, keep: usize) -> Result<Arc<Self>> {
        super::shared_instance(&REGISTRY, dir, || Self::load(dir, rotate_bytes, keep))
    }

    /// The same as [`open`](Self::open): the one instance of `dir`.
    pub fn shared(dir: &Path, rotate_bytes: u64, keep: usize) -> Result<Arc<Self>> {
        Self::open(dir, rotate_bytes, keep)
    }

    fn load(dir: &Path, rotate_bytes: u64, keep: usize) -> Result<Self> {
        private_dir(dir)?;
        let cur = dir.join("access.jsonl");
        let current = read_text(&cur)?;
        let (_, mut head) = parse_lines(&current);
        let gens = archive_generations(dir, STEM)?;
        let newest = gens.last().copied().unwrap_or(0);
        if head == 0 && newest > 0 {
            head = parse_lines(&read_text(&dir.join(format!("access.{newest}.jsonl")))?).1;
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            rotate_bytes,
            keep,
            inner: Mutex::new(Inner {
                next_seq: head + 1,
                generation: newest + 1,
                tail_clean: current.is_empty() || current.ends_with('\n'),
                len: current.len() as u64,
                file: None,
            }),
        })
    }

    fn current(&self) -> PathBuf {
        self.dir.join("access.jsonl")
    }

    /// Append one row and return the row AS STORED (cleaned and capped): feed
    /// THAT row to [`Aggregates::record`], never the caller-built one, or the
    /// live aggregate would disagree with a rebuild from the file (two ids that
    /// share a 64-character prefix are one id once stored).
    ///
    /// One `write(2)` of the whole line; NO fsync (see [`sync`](Self::sync)). Rotates first when the current
    /// file is over its size, then drops generations beyond `keep` that are
    /// also older than the window (retention is by age AND count).
    pub fn append(&self, row: NewAccess) -> Result<AccessRow> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let seq = inner.next_seq;
        let mut hit_ids = row.hit_ids;
        if let Some(h) = hit_ids.as_mut() {
            h.truncate(HIT_IDS_MAX);
            for id in h.iter_mut() {
                *id = clean_field(id, 64);
            }
        }
        let stored = AccessRow {
            seq,
            at: row.at,
            grant: clean_field(&row.grant, 64),
            verb: row.verb,
            kb: opt(row.kb, 128),
            doc: opt(row.doc, 64),
            rel: opt(row.rel, 512),
            rev: opt(row.rev, 32),
            offset: row.offset,
            limit: row.limit,
            doc_bytes: row.doc_bytes,
            bytes_out: row.bytes_out,
            q: opt(row.q, 200),
            q_len: row.q_len,
            hits: row.hits,
            hit_ids,
            status: row.status,
            code: opt(row.code, 64),
            net: clean_field(&row.net, 64),
        };
        let mut line = serde_json::to_string(&stored)
            .map_err(|e| Error::BadRequest(format!("guest-access-encode: {e}")))?;
        line.push('\n');

        if inner.len > 0 && inner.len >= self.rotate_bytes {
            inner.file = None;
            std::fs::rename(
                self.current(),
                self.dir.join(format!("access.{}.jsonl", inner.generation)),
            )?;
            inner.generation += 1;
            inner.len = 0;
            inner.tail_clean = true;
            // Retention is best effort: a directory that cannot be listed
            // keeps its archives until the next rotation (the log is an
            // operational window, not a ledger; the acts ledger propagates).
            //
            // An archive is deleted only when more than `keep` exist AND it is
            // older than the window the board and the budgets read: its mtime
            // is the time of its newest row, and one whose age cannot be read
            // is kept. Disk use is therefore bounded by what the grants can
            // write in 24 hours, never by a row count that a busy grant could
            // outrun (rows younger than the window deleted = a hole in the
            // audit and a budget rebuilt from the log that undercounts).
            let gens = archive_generations(&self.dir, STEM).unwrap_or_default();
            if gens.len() > self.keep {
                let cutoff = std::time::SystemTime::now()
                    .checked_sub(std::time::Duration::from_secs(WINDOW_SECS as u64));
                for g in &gens[..gens.len() - self.keep] {
                    let path = self.dir.join(format!("access.{g}.jsonl"));
                    let old = match (cutoff, std::fs::metadata(&path).and_then(|m| m.modified())) {
                        (Some(cut), Ok(mtime)) => mtime < cut,
                        _ => false,
                    };
                    if old {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }
        }
        if inner.file.is_none() {
            inner.file = Some(open_append_private(&self.current())?);
        }
        inner.next_seq = seq + 1;
        let tail_clean = inner.tail_clean;
        let mut buf = Vec::with_capacity(line.len() + 1);
        if !tail_clean {
            buf.push(b'\n');
        }
        buf.extend_from_slice(line.as_bytes());
        let written = inner.file.as_mut().map(|f| f.write_all(&buf));
        match written {
            Some(Ok(())) => {
                inner.len = inner.len.saturating_add(buf.len() as u64);
                inner.tail_clean = true;
                Ok(stored)
            }
            Some(Err(e)) => {
                inner.tail_clean = false;
                inner.file = None;
                Err(e.into())
            }
            None => Err(Error::BadRequest("guest-access-no-file".into())),
        }
    }

    /// fsync the current file. The server calls this on a timer.
    pub fn sync(&self) -> Result<()> {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(f) = inner.file.as_ref() {
            f.sync_all()?;
        }
        Ok(())
    }

    /// The highest `seq` minted so far (0 when empty).
    pub fn head_seq(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .next_seq
            - 1
    }

    /// Files newest first: the current file, then archives by descending
    /// generation.
    fn files_newest_first(&self) -> Vec<PathBuf> {
        let mut v = vec![self.current()];
        // Best effort: an unlistable directory shows only the current file;
        // the read of that file reports the real error.
        for g in archive_generations(&self.dir, STEM)
            .unwrap_or_default()
            .into_iter()
            .rev()
        {
            v.push(self.dir.join(format!("access.{g}.jsonl")));
        }
        v
    }

    /// Up to `limit` rows matching `filter` with `seq < before_seq`, newest
    /// first, across generations: no gap and no duplicate between pages.
    ///
    /// The CURRENT file is read BEFORE the archives are listed: a rotation
    /// between the two then shows the same rows twice (once in the file read,
    /// once in the new archive) instead of hiding a whole generation of the
    /// newest rows; a row whose seq is not below the last one visited is
    /// skipped, so the overlap is dropped.
    pub fn page(&self, before_seq: Option<u64>, limit: usize, filter: &Filter) -> Result<Page> {
        let limit = limit.max(1);
        let before = before_seq.unwrap_or(u64::MAX);
        let mut rows: Vec<AccessRow> = Vec::new();
        let mut last_seen = u64::MAX;
        let mut full = false;
        let mut take = |file_rows: Vec<AccessRow>| {
            for r in file_rows.into_iter().rev() {
                if r.seq >= last_seen {
                    continue;
                }
                last_seen = r.seq;
                if r.seq < before && filter.matches(&r) {
                    rows.push(r);
                    if rows.len() > limit {
                        return true;
                    }
                }
            }
            false
        };
        let (current, _) = parse_lines(&read_text(&self.current())?);
        full |= take(current);
        if !full {
            // Best effort, as in `files_newest_first`: an unlistable directory
            // shows only the current file.
            for g in archive_generations(&self.dir, STEM)
                .unwrap_or_default()
                .into_iter()
                .rev()
            {
                let path = self.dir.join(format!("access.{g}.jsonl"));
                if take(parse_lines(&read_text(&path)?).0) {
                    break;
                }
            }
        }
        let next_before = if rows.len() > limit {
            rows.truncate(limit);
            rows.last().map(|r| r.seq)
        } else {
            None
        };
        Ok(Page { rows, next_before })
    }

    /// The `at` of the oldest retained row: how far back the log reaches.
    /// Reads the oldest generation line by line and stops at the first row
    /// that decodes, so an 8 MiB archive is not parsed to learn one number.
    pub fn floor_at(&self) -> Result<Option<i64>> {
        use std::io::BufRead as _;
        for path in self.files_newest_first().into_iter().rev() {
            let f = match std::fs::File::open(&path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            for line in std::io::BufReader::new(f).split(b'\n') {
                let line = line?;
                if let Ok(r) = serde_json::from_slice::<AccessRow>(&line) {
                    return Ok(Some(r.at));
                }
            }
        }
        Ok(None)
    }

    /// Every retained row with `at >= since_at`, oldest first. For the boot
    /// rebuild of [`Aggregates`]; older generations are skipped once one
    /// begins before `since_at`.
    pub fn scan_since(&self, since_at: i64) -> Result<Vec<AccessRow>> {
        let mut newest_first: Vec<Vec<AccessRow>> = Vec::new();
        for path in self.files_newest_first() {
            let (rows, _) = parse_lines(&read_text(&path)?);
            let starts_before = rows.first().is_some_and(|r| r.at < since_at);
            newest_first.push(rows.into_iter().filter(|r| r.at >= since_at).collect());
            if starts_before {
                break;
            }
        }
        let mut out: Vec<AccessRow> = newest_first.into_iter().rev().flatten().collect();
        out.sort_by_key(|r| r.seq);
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// The rolling aggregate
// ---------------------------------------------------------------------------

/// The per-grant daily caps the budgets enforce.
#[derive(Debug, Clone, Copy)]
pub struct Caps {
    pub bytes_per_day: u64,
    pub docs_per_day: u64,
}

/// One network a grant was seen from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetSeen {
    pub net: String,
    pub first_at: i64,
    pub last_at: i64,
}

/// A grant's last 24 hours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GrantStats {
    /// Newest call (`drops` polling excluded); not limited to the window.
    pub last_call_at: Option<i64>,
    /// Calls in the window, `drops` polling excluded.
    pub calls: u64,
    /// `read` and `outline` calls.
    pub reads: u64,
    pub searches: u64,
    pub lists: u64,
    /// Calls that answered 400 or above.
    pub refusals: u64,
    pub bytes_out: u64,
    /// Distinct `kb/doc` among reads and outlines.
    pub distinct_docs: u64,
    /// The newest eight, newest last-seen first; not limited to the window.
    pub networks: Vec<NetSeen>,
}

const NETWORKS_KEPT: usize = 8;

#[derive(Debug, Clone)]
struct Ev {
    at: i64,
    verb: Verb,
    bytes_out: u64,
    doc: Option<String>,
    refusal: bool,
}

#[derive(Debug, Default)]
struct PerGrant {
    events: VecDeque<Ev>,
    last_call_at: Option<i64>,
    nets: Vec<NetSeen>,
}

/// The in-memory rollup. Not `Sync` by itself: the daemon keeps it behind a
/// lock next to the log.
#[derive(Debug, Default)]
pub struct Aggregates {
    grants: BTreeMap<String, PerGrant>,
}

impl Aggregates {
    /// Build from rows (the boot scan). Equivalent to feeding each row
    /// through [`record`](Self::record).
    pub fn rebuild(rows: &[AccessRow], now: i64) -> Self {
        let mut a = Self::default();
        let mut sorted: Vec<&AccessRow> = rows.iter().collect();
        sorted.sort_by_key(|r| r.seq);
        for r in sorted {
            a.record(r);
        }
        for g in a.grants.values_mut() {
            prune(g, now);
        }
        a
    }

    /// Fold one more row in.
    pub fn record(&mut self, row: &AccessRow) {
        // Status polling is not presence: it moves nothing.
        if row.verb == Verb::Drops {
            return;
        }
        let g = self.grants.entry(row.grant.clone()).or_default();
        g.last_call_at = Some(g.last_call_at.map_or(row.at, |t| t.max(row.at)));
        match g.nets.iter_mut().find(|n| n.net == row.net) {
            Some(n) => {
                n.first_at = n.first_at.min(row.at);
                n.last_at = n.last_at.max(row.at);
            }
            None => g.nets.push(NetSeen {
                net: row.net.clone(),
                first_at: row.at,
                last_at: row.at,
            }),
        }
        g.nets
            .sort_by(|a, b| b.last_at.cmp(&a.last_at).then_with(|| a.net.cmp(&b.net)));
        g.nets.truncate(NETWORKS_KEPT);
        // A refused read named its document in the LOG, but delivered none:
        // it is a call, a refusal and its bytes, never a document of the
        // `docs_per_day` budget.
        let doc = match (row.verb, &row.kb, &row.doc) {
            (Verb::Read | Verb::Outline, Some(kb), Some(doc)) if row.status < 400 => {
                Some(format!("{kb}/{doc}"))
            }
            // A session is a document of its own namespace: the id of a
            // session can never collide with a `{kb}/{doc}` key.
            (Verb::Session, _, Some(doc)) if row.status < 400 => Some(format!("session:{doc}")),
            _ => None,
        };
        g.events.push_back(Ev {
            at: row.at,
            verb: row.verb,
            bytes_out: row.bytes_out,
            doc,
            refusal: row.status >= 400,
        });
        // Bounded memory: an event older than the window can never be read
        // again, so it goes now rather than when `stats` happens to run (a
        // grant polling at its rate limit would otherwise grow this for the
        // daemon's whole uptime). Rows arrive in near time order, so the
        // stale ones are at the front: pop, never rescan.
        let newest = g.last_call_at.unwrap_or(row.at);
        let floor = newest - WINDOW_SECS;
        while g.events.front().is_some_and(|e| e.at <= floor) {
            g.events.pop_front();
        }
    }

    /// The grant's numbers over the trailing 24 hours (older events are
    /// pruned first).
    pub fn stats(&mut self, grant: &str, now: i64) -> GrantStats {
        let Some(g) = self.grants.get_mut(grant) else {
            return GrantStats::default();
        };
        prune(g, now);
        let mut s = GrantStats {
            last_call_at: g.last_call_at,
            networks: g.nets.clone(),
            ..GrantStats::default()
        };
        let mut docs = BTreeSet::new();
        for e in &g.events {
            s.calls += 1;
            s.bytes_out = s.bytes_out.saturating_add(e.bytes_out);
            s.refusals += u64::from(e.refusal);
            match e.verb {
                Verb::Read | Verb::Outline | Verb::Session => s.reads += 1,
                Verb::Search => s.searches += 1,
                Verb::List | Verb::Sessions => s.lists += 1,
                Verb::Identity | Verb::Drops | Verb::Drop | Verb::Withdraw | Verb::Unknown => {}
            }
            if let Some(d) = &e.doc {
                docs.insert(d.as_str());
            }
        }
        s.distinct_docs = docs.len() as u64;
        s
    }

    /// `Some(why)` once the window's bytes or distinct documents have REACHED
    /// the cap (equal counts: the next call would cross it). Stays `Some`
    /// until the window slides past enough events.
    pub fn over_budget(&mut self, grant: &str, caps: &Caps, now: i64) -> Option<&'static str> {
        let s = self.stats(grant, now);
        if s.bytes_out >= caps.bytes_per_day {
            Some("budget-bytes")
        } else if s.distinct_docs >= caps.docs_per_day {
            Some("budget-docs")
        } else {
            None
        }
    }
}

fn prune(g: &mut PerGrant, now: i64) {
    let floor = now - WINDOW_SECS;
    g.events.retain(|e| e.at > floor);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn row(at: i64, grant: &str, verb: Verb) -> NewAccess {
        NewAccess::new(at, grant, verb, 200, "203.0.113.0/24")
    }

    fn read(at: i64, grant: &str, doc: &str, bytes: u64) -> NewAccess {
        let mut r = row(at, grant, Verb::Read);
        r.kb = Some("docs".into());
        r.doc = Some(doc.into());
        r.bytes_out = bytes;
        r
    }

    fn open(dir: &Path, rotate: u64, keep: usize) -> Arc<AccessLog> {
        AccessLog::open(&dir.join("guest").join("access"), rotate, keep).unwrap()
    }

    #[test]
    fn append_returns_the_stored_row_so_the_live_aggregate_equals_a_rebuild() {
        let t = tempfile::tempdir().unwrap();
        let l = open(t.path(), 1 << 20, 4);
        let prefix = "p".repeat(64);
        let mut live = Aggregates::default();
        let mut raw_fed = Aggregates::default();
        for tail in ["one", "two"] {
            let mut r = row(10, "aaaaaaaa", Verb::Read);
            r.kb = Some("docs".into());
            r.doc = Some(format!("{prefix}{tail}"));
            r.bytes_out = 1;
            let as_built = AccessRow {
                seq: 0,
                at: r.at,
                grant: r.grant.clone(),
                verb: r.verb,
                kb: r.kb.clone(),
                doc: r.doc.clone(),
                rel: None,
                rev: None,
                offset: None,
                limit: None,
                doc_bytes: None,
                bytes_out: r.bytes_out,
                q: None,
                q_len: None,
                hits: None,
                hit_ids: None,
                status: r.status,
                code: None,
                net: r.net.clone(),
            };
            raw_fed.record(&as_built);
            let stored = l.append(r).unwrap();
            assert_eq!(stored.doc.as_deref().unwrap().chars().count(), 64);
            live.record(&stored);
        }
        let rows = l.scan_since(0).unwrap();
        let mut rebuilt = Aggregates::rebuild(&rows, 100);
        assert_eq!(live.stats("aaaaaaaa", 100), rebuilt.stats("aaaaaaaa", 100));
        assert_eq!(live.stats("aaaaaaaa", 100).distinct_docs, 1);
        // feeding the caller-built row instead would have counted two
        assert_eq!(raw_fed.stats("aaaaaaaa", 100).distinct_docs, 2);
    }

    #[test]
    fn append_cleans_text_caps_hit_ids_and_stores_private_files() {
        let t = tempfile::tempdir().unwrap();
        let l = open(t.path(), 1 << 20, 4);
        let mut r = row(10, "deadbeef", Verb::Search);
        r.q = Some(format!("a\nb \u{202E}{}", "x".repeat(300)));
        r.hit_ids = Some((0..40).map(|i| format!("id{i}")).collect());
        assert_eq!(l.append(r).unwrap().seq, 1);
        let p = l.page(None, 10, &Filter::default()).unwrap();
        let got = &p.rows[0];
        assert_eq!(got.q.as_deref().unwrap().chars().count(), 200);
        assert!(!got.q.as_ref().unwrap().contains('\u{202E}'));
        assert_eq!(got.hit_ids.as_ref().unwrap().len(), HIT_IDS_MAX);
        let dir = t.path().join("guest").join("access");
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(dir.join("access.jsonl"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        // a probe is recorded with q_len and no q
        let mut probe = row(11, "deadbeef", Verb::Search);
        probe.q_len = Some(30);
        l.append(probe).unwrap();
        let got = &l.page(None, 1, &Filter::default()).unwrap().rows[0];
        assert!(got.q.is_none() && got.q_len == Some(30));
    }

    #[test]
    fn seq_survives_reopen_and_a_torn_tail_is_skipped() {
        let t = tempfile::tempdir().unwrap();
        let l = open(t.path(), 1 << 20, 4);
        l.append(row(1, "g", Verb::List)).unwrap();
        l.append(row(2, "g", Verb::List)).unwrap();
        l.sync().unwrap();
        drop(l);
        let p = t.path().join("guest/access/access.jsonl");
        let mut s = std::fs::read_to_string(&p).unwrap();
        s.push_str("{\"seq\":3,\"at\":9,\"gra");
        std::fs::write(&p, s).unwrap();
        let l = open(t.path(), 1 << 20, 4);
        assert_eq!(l.head_seq(), 3);
        assert_eq!(l.append(row(3, "g", Verb::List)).unwrap().seq, 4);
        let seqs: Vec<u64> = l
            .page(None, 10, &Filter::default())
            .unwrap()
            .rows
            .iter()
            .map(|r| r.seq)
            .collect();
        assert_eq!(seqs, vec![4, 2, 1]);
    }

    #[test]
    fn rotation_retention_and_floor_move_together() {
        let t = tempfile::tempdir().unwrap();
        let l = open(t.path(), 400, 2);
        let dir = t.path().join("guest/access");
        for i in 0..40 {
            l.append(row(100 + i, "g", Verb::List)).unwrap();
            // Retention deletes only archives older than the 24 h window (Z6):
            // age every archive so this keeps testing the COUNT rule.
            age_archives(&dir);
        }
        let gens = archive_generations(&dir, STEM).unwrap();
        assert_eq!(
            gens.len(),
            2,
            "retention keeps exactly `keep` generations: {gens:?}"
        );
        assert!(gens[0] > 1, "the oldest generations were deleted: {gens:?}");
        let all = l.page(None, 1000, &Filter::default()).unwrap();
        assert!(all.rows.len() < 40, "old rows fell out of retention");
        let oldest = all.rows.last().unwrap();
        assert_eq!(l.floor_at().unwrap(), Some(oldest.at));
        assert!(oldest.at > 100, "floor moved up");
        // newest-first and gapless across the surviving generations
        let seqs: Vec<u64> = all.rows.iter().map(|r| r.seq).collect();
        let want: Vec<u64> = (oldest.seq..=40).rev().collect();
        assert_eq!(seqs, want);
    }

    /// Make every archive look two days old (its mtime is the time of its
    /// newest row).
    fn age_archives(dir: &Path) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86_400);
        for g in archive_generations(dir, STEM).unwrap() {
            let f = std::fs::OpenOptions::new()
                .write(true)
                .open(dir.join(format!("access.{g}.jsonl")))
                .unwrap();
            f.set_modified(old).unwrap();
        }
    }

    /// Z6: rows younger than the window are never deleted by retention, even
    /// past `keep` archives (a busy grant could otherwise outrun a row count
    /// and leave a hole in the audit and an undercounting budget rebuild). An
    /// archive that IS old goes at the next rotation. Replace the age test with
    /// the old count-only rule and the first assertion fails.
    #[test]
    fn retention_keeps_every_row_younger_than_the_window_and_deletes_an_old_archive() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("guest/access");
        let l = open(t.path(), 300, 1);
        let now = chrono::Utc::now().timestamp();
        for i in 0..60 {
            l.append(row(now - 60 + i, "g", Verb::List)).unwrap();
        }
        let gens = archive_generations(&dir, STEM).unwrap();
        assert!(gens.len() > 3, "several rotations happened: {gens:?}");
        let rows = l.scan_since(now - WINDOW_SECS).unwrap();
        assert_eq!(rows.len(), 60, "no young row was deleted by retention");
        // Make the OLDEST archive old: the next rotation deletes it, and only it.
        let oldest = gens[0];
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(dir.join(format!("access.{oldest}.jsonl")))
            .unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86_400))
            .unwrap();
        for i in 60..90 {
            l.append(row(now + i, "g", Verb::List)).unwrap();
        }
        let after = archive_generations(&dir, STEM).unwrap();
        assert!(
            !after.contains(&oldest),
            "the old archive was deleted: {after:?}"
        );
        assert!(
            after.contains(&gens[1]),
            "a young archive beyond `keep` was kept: {after:?}"
        );
    }

    /// Z5: `record` bounds the grant's events by the window itself, without
    /// `stats` ever being called. Delete the pop loop and all rows remain.
    #[test]
    fn record_drops_events_older_than_the_window_without_stats_being_called() {
        let mut a = Aggregates::default();
        let day = WINDOW_SECS;
        let base = 10 * day;
        // one row per hour over three days
        for h in 0..72i64 {
            a.record(&mk(
                h as u64 + 1,
                base + h * 3_600,
                "g",
                Verb::Identity,
                None,
                1,
                200,
                "n",
            ));
        }
        let held = a.grants.get("g").unwrap().events.len();
        assert!(
            (24..=25).contains(&held),
            "only the last 24 h of events are held: {held}"
        );
        // and the numbers `stats` reports are the same as before the pruning
        let s = a.stats("g", base + 71 * 3_600);
        assert_eq!(s.calls as usize, held.min(24));
    }

    /// Z1: a call that names no verb counts as a call and a refusal, never as a
    /// read, a search or a list.
    #[test]
    fn an_unknown_call_is_a_call_and_a_refusal_and_never_a_read() {
        let mut a = Aggregates::default();
        a.record(&mk(1, 100, "g", Verb::Unknown, None, 0, 404, "n"));
        let s = a.stats("g", 200);
        assert_eq!(
            (
                s.calls,
                s.refusals,
                s.reads,
                s.searches,
                s.lists,
                s.distinct_docs
            ),
            (1, 1, 0, 0, 0, 0)
        );
        assert_eq!(s.last_call_at, Some(100));
    }

    #[test]
    fn page_crosses_a_generation_boundary_without_gap_or_duplicate() {
        let t = tempfile::tempdir().unwrap();
        let l = open(t.path(), 300, 16);
        for i in 0..25 {
            l.append(row(i, "g", Verb::List)).unwrap();
        }
        assert!(!archive_generations(&t.path().join("guest/access"), STEM)
            .unwrap()
            .is_empty());
        let mut got = Vec::new();
        let mut before = None;
        loop {
            let p = l.page(before, 4, &Filter::default()).unwrap();
            got.extend(p.rows.iter().map(|r| r.seq));
            match p.next_before {
                Some(b) => before = Some(b),
                None => break,
            }
        }
        assert_eq!(got, (1..=25).rev().collect::<Vec<u64>>());
    }

    #[test]
    fn page_shows_a_row_once_when_a_rotation_left_it_in_two_files() {
        // What a rotation between "read the current file" and "list the
        // archives" leaves behind: the same rows in the file read AND in the
        // new archive. The page must still hold each seq once.
        let t = tempfile::tempdir().unwrap();
        let l = open(t.path(), 1 << 20, 16);
        for i in 0..6 {
            l.append(row(i, "g", Verb::List)).unwrap();
        }
        let dir = t.path().join("guest").join("access");
        std::fs::copy(dir.join("access.jsonl"), dir.join("access.1.jsonl")).unwrap();
        let p = l.page(None, 100, &Filter::default()).unwrap();
        let got: Vec<u64> = p.rows.iter().map(|r| r.seq).collect();
        assert_eq!(got, vec![6, 5, 4, 3, 2, 1]);
    }

    #[test]
    fn floor_at_is_the_first_decodable_row_of_the_oldest_generation() {
        let t = tempfile::tempdir().unwrap();
        let l = open(t.path(), 300, 16);
        assert_eq!(l.floor_at().unwrap(), None);
        for i in 0..25 {
            l.append(row(1000 + i, "g", Verb::List)).unwrap();
        }
        assert_eq!(l.floor_at().unwrap(), Some(1000));
        // A damaged leading line and a blank one do not hide the first row
        // that decodes, and an emptied oldest archive falls through to the
        // next one.
        let dir = t.path().join("guest").join("access");
        let gens = archive_generations(&dir, STEM).unwrap();
        let oldest = dir.join(format!("access.{}.jsonl", gens[0]));
        let text = std::fs::read_to_string(&oldest).unwrap();
        std::fs::write(&oldest, format!("{{ not a row\n\n{text}")).unwrap();
        assert_eq!(l.floor_at().unwrap(), Some(1000));
        std::fs::write(&oldest, "").unwrap();
        let next = dir.join(format!("access.{}.jsonl", gens[1]));
        let first_at = std::fs::read_to_string(&next)
            .unwrap()
            .lines()
            .find_map(|l| serde_json::from_str::<AccessRow>(l).ok())
            .unwrap()
            .at;
        assert_eq!(l.floor_at().unwrap(), Some(first_at));
    }

    #[test]
    fn filters_select_by_grant_verb_kb_doc_and_status_class() {
        let t = tempfile::tempdir().unwrap();
        let l = open(t.path(), 1 << 20, 4);
        l.append(read(1, "aaaaaaaa", "d1", 10)).unwrap();
        l.append(read(2, "bbbbbbbb", "d2", 10)).unwrap();
        let mut refused = read(3, "aaaaaaaa", "d3", 0);
        refused.status = 404;
        l.append(refused).unwrap();
        l.append(row(4, "aaaaaaaa", Verb::Search)).unwrap();
        let seqs = |f: Filter| -> Vec<u64> {
            l.page(None, 100, &f)
                .unwrap()
                .rows
                .iter()
                .map(|r| r.seq)
                .collect()
        };
        assert_eq!(
            seqs(Filter {
                grant: Some("aaaaaaaa".into()),
                ..Default::default()
            }),
            vec![4, 3, 1]
        );
        assert_eq!(
            seqs(Filter {
                verb: Some(Verb::Search),
                ..Default::default()
            }),
            vec![4]
        );
        assert_eq!(
            seqs(Filter {
                kb: Some("docs".into()),
                ..Default::default()
            }),
            vec![3, 2, 1]
        );
        assert_eq!(
            seqs(Filter {
                doc: Some("d2".into()),
                ..Default::default()
            }),
            vec![2]
        );
        assert_eq!(
            seqs(Filter {
                status_class: Some(4),
                ..Default::default()
            }),
            vec![3]
        );
        assert_eq!(
            seqs(Filter {
                status_class: Some(2),
                ..Default::default()
            }),
            vec![4, 2, 1]
        );
    }

    #[test]
    fn scan_since_returns_only_recent_rows_oldest_first() {
        let t = tempfile::tempdir().unwrap();
        let l = open(t.path(), 300, 16);
        for i in 0..30 {
            l.append(row(i * 10, "g", Verb::List)).unwrap();
        }
        let rows = l.scan_since(200).unwrap();
        assert_eq!(rows.first().unwrap().at, 200);
        assert_eq!(rows.last().unwrap().at, 290);
        assert_eq!(rows.len(), 10);
        assert!(rows.windows(2).all(|w| w[0].seq + 1 == w[1].seq));
    }

    #[allow(clippy::too_many_arguments)]
    fn mk(
        seq: u64,
        at: i64,
        grant: &str,
        verb: Verb,
        doc: Option<&str>,
        bytes: u64,
        status: u16,
        net: &str,
    ) -> AccessRow {
        AccessRow {
            seq,
            at,
            grant: grant.into(),
            verb,
            kb: doc.map(|_| "docs".to_string()),
            doc: doc.map(str::to_string),
            rel: None,
            rev: None,
            offset: None,
            limit: None,
            doc_bytes: None,
            bytes_out: bytes,
            q: None,
            q_len: None,
            hits: None,
            hit_ids: None,
            status,
            code: None,
            net: net.into(),
        }
    }

    #[test]
    fn drops_polling_is_not_presence_and_not_a_call() {
        let mut a = Aggregates::default();
        a.record(&mk(1, 100, "g", Verb::Read, Some("d1"), 50, 200, "n1"));
        a.record(&mk(2, 900, "g", Verb::Drops, None, 40, 200, "n2"));
        let s = a.stats("g", 1000);
        assert_eq!(
            (s.last_call_at, s.calls, s.reads, s.bytes_out),
            (Some(100), 1, 1, 50)
        );
        assert_eq!(s.networks.len(), 1, "a polling network is not recorded");
        assert_eq!(a.stats("nobody", 1000), GrantStats::default());
    }

    #[test]
    fn refused_reads_of_many_documents_leave_the_document_budget_untouched() {
        let mut a = Aggregates::default();
        for i in 0..200u64 {
            a.record(&mk(
                i,
                1_000 + i as i64,
                "g",
                Verb::Read,
                Some(&format!("d{i}")),
                100,
                413,
                "n1",
            ));
        }
        let s = a.stats("g", 2_000);
        assert_eq!((s.calls, s.refusals, s.bytes_out), (200, 200, 20_000));
        assert_eq!(s.distinct_docs, 0);
        let caps = Caps {
            bytes_per_day: u64::MAX,
            docs_per_day: 5,
        };
        assert_eq!(a.over_budget("g", &caps, 2_000), None);
    }

    #[test]
    fn stats_count_verbs_refusals_and_distinct_docs_in_the_window_only() {
        let mut a = Aggregates::default();
        a.record(&mk(1, 0, "g", Verb::Read, Some("old"), 999, 200, "n1"));
        a.record(&mk(2, 100_000, "g", Verb::Read, Some("d1"), 10, 200, "n1"));
        a.record(&mk(
            3,
            100_010,
            "g",
            Verb::Outline,
            Some("d1"),
            5,
            200,
            "n1",
        ));
        a.record(&mk(4, 100_020, "g", Verb::Read, Some("d2"), 7, 404, "n2"));
        a.record(&mk(5, 100_030, "g", Verb::Search, None, 3, 200, "n1"));
        a.record(&mk(6, 100_040, "g", Verb::List, None, 2, 429, "n1"));
        a.record(&mk(7, 100_050, "g", Verb::Identity, None, 1, 200, "n1"));
        let s = a.stats("g", 100_100);
        assert_eq!(s.calls, 6, "the event at t=0 is older than 24 h");
        assert_eq!((s.reads, s.searches, s.lists), (3, 1, 1));
        assert_eq!(s.refusals, 2);
        assert_eq!(s.bytes_out, 10 + 5 + 7 + 3 + 2 + 1);
        assert_eq!(
            s.distinct_docs, 1,
            "d1 read and outlined once; d2 was refused (404) and delivered nothing"
        );
        assert_eq!(s.last_call_at, Some(100_050));
        assert_eq!(
            s.networks
                .iter()
                .map(|n| n.net.as_str())
                .collect::<Vec<_>>(),
            vec!["n1", "n2"]
        );
        assert_eq!(s.networks[1].first_at, 100_020);
    }

    /// The submit and the withdraw are calls and refusals, never reads and
    /// never documents of the budget; the list is in the log but not a call.
    /// Make `record` skip `Drop`/`Withdraw` (like `Drops`) and `calls` is 0.
    #[test]
    fn a_submit_and_a_withdraw_count_as_calls_and_refusals_but_never_as_reads() {
        let mut a = Aggregates::default();
        a.record(&mk(
            1,
            100,
            "g",
            Verb::Drop,
            Some("d-00000001"),
            9,
            201,
            "n",
        ));
        a.record(&mk(2, 101, "g", Verb::Drop, None, 9, 422, "n"));
        a.record(&mk(3, 102, "g", Verb::Withdraw, None, 9, 404, "n"));
        a.record(&mk(4, 103, "g", Verb::Drops, None, 9, 200, "n"));
        let s = a.stats("g", 200);
        assert_eq!(s.calls, 3);
        assert_eq!(s.refusals, 2);
        assert_eq!((s.reads, s.searches, s.lists), (0, 0, 0));
        assert_eq!(s.distinct_docs, 0, "a drop id is never a budget document");
        assert_eq!(s.last_call_at, Some(102), "the list is not presence");
        for v in [Verb::Drop, Verb::Withdraw] {
            let j = serde_json::to_string(&v).unwrap();
            assert_eq!(serde_json::from_str::<Verb>(&j).unwrap(), v);
        }
    }

    /// A session read is a read of a document of its own namespace (its row
    /// names no corpus), its bytes count, and the session list is a list. Drop
    /// the `Session` arms and `reads` or `distinct_docs` stays 0.
    #[test]
    fn a_session_read_is_a_read_of_a_distinct_document_and_the_session_list_is_a_list() {
        let mut a = Aggregates::default();
        let mut s1 = mk(1, 100, "g", Verb::Session, Some("sess-1"), 700, 200, "n");
        s1.kb = None;
        a.record(&s1);
        let mut again = mk(2, 101, "g", Verb::Session, Some("sess-1"), 300, 200, "n");
        again.kb = None;
        a.record(&again);
        let mut s2 = mk(3, 102, "g", Verb::Session, Some("sess-2"), 100, 200, "n");
        s2.kb = None;
        a.record(&s2);
        // a refused read is no document
        let mut gone = mk(4, 103, "g", Verb::Session, Some("sess-3"), 10, 404, "n");
        gone.kb = None;
        a.record(&gone);
        a.record(&mk(5, 104, "g", Verb::Sessions, None, 50, 200, "n"));
        let s = a.stats("g", 200);
        assert_eq!(
            (s.reads, s.lists),
            (4, 1),
            "a refused read is still a read call"
        );
        assert_eq!(s.distinct_docs, 2, "two sessions, the repeat counted once");
        assert_eq!(s.bytes_out, 700 + 300 + 100 + 10 + 50);
        for v in [Verb::Sessions, Verb::Session] {
            let j = serde_json::to_string(&v).unwrap();
            assert_eq!(serde_json::from_str::<Verb>(&j).unwrap(), v);
        }
    }

    #[test]
    fn networks_keep_the_newest_eight() {
        let mut a = Aggregates::default();
        for i in 0..12 {
            a.record(&mk(
                i + 1,
                i as i64,
                "g",
                Verb::List,
                None,
                0,
                200,
                &format!("10.0.{i}.0/24"),
            ));
        }
        let s = a.stats("g", 50);
        assert_eq!(s.networks.len(), 8);
        assert_eq!(s.networks[0].net, "10.0.11.0/24");
        assert_eq!(s.networks[7].net, "10.0.4.0/24");
    }

    #[test]
    fn the_budget_trips_exactly_at_the_cap_and_stays_tripped_until_the_window_slides() {
        let caps = Caps {
            bytes_per_day: 100,
            docs_per_day: 3,
        };
        let mut a = Aggregates::default();
        a.record(&mk(1, 1_000, "g", Verb::Read, Some("d1"), 60, 200, "n"));
        assert_eq!(a.over_budget("g", &caps, 1_001), None);
        a.record(&mk(2, 1_010, "g", Verb::Read, Some("d2"), 39, 200, "n"));
        assert_eq!(a.over_budget("g", &caps, 1_011), None, "99 of 100 bytes");
        a.record(&mk(3, 1_020, "g", Verb::Search, None, 1, 200, "n"));
        assert_eq!(
            a.over_budget("g", &caps, 1_021),
            Some("budget-bytes"),
            "exactly 100"
        );
        // stays tripped while nothing leaves the window
        assert_eq!(a.over_budget("g", &caps, 80_000), Some("budget-bytes"));
        // the first event (t = 1_000) slides out once now - 86_400 reaches it
        assert_eq!(a.over_budget("g", &caps, 87_399), Some("budget-bytes"));
        assert_eq!(
            a.over_budget("g", &caps, 87_400),
            None,
            "60 bytes left the window"
        );
        // docs: three distinct documents trip it, a repeat read does not count
        let mut b = Aggregates::default();
        for (i, d) in ["a", "b", "a", "c"].iter().enumerate() {
            b.record(&mk(
                i as u64 + 1,
                10 + i as i64,
                "g",
                Verb::Read,
                Some(d),
                0,
                200,
                "n",
            ));
            let want = if i == 3 { Some("budget-docs") } else { None };
            assert_eq!(b.over_budget("g", &caps, 20), want, "after {d}");
        }
        assert_eq!(
            b.over_budget("other", &caps, 20),
            None,
            "budgets are per grant"
        );
    }

    /// A tiny deterministic generator (no rand dependency).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }
    }

    #[test]
    fn rebuild_equals_recording_row_by_row_and_equals_a_direct_recount() {
        let verbs = [
            Verb::Identity,
            Verb::Search,
            Verb::List,
            Verb::Read,
            Verb::Outline,
            Verb::Drops,
        ];
        let mut rng = Lcg(7);
        let mut rows = Vec::new();
        for seq in 1..=200u64 {
            let verb = verbs[rng.next(6) as usize];
            let doc =
                matches!(verb, Verb::Read | Verb::Outline).then(|| format!("d{}", rng.next(9)));
            let status = [200, 200, 200, 404, 429][rng.next(5) as usize];
            rows.push(mk(
                seq,
                seq as i64 * 700,
                &format!("g{}", rng.next(3)),
                verb,
                doc.as_deref(),
                rng.next(500),
                status,
                &format!("n{}", rng.next(4)),
            ));
        }
        let now = 200 * 700 + 5;
        let mut rebuilt = Aggregates::rebuild(&rows, now);
        let mut folded = Aggregates::default();
        for r in &rows {
            folded.record(r);
        }
        for g in ["g0", "g1", "g2"] {
            let s = rebuilt.stats(g, now);
            assert_eq!(s, folded.stats(g, now), "{g}");
            // the oracle: filter the raw rows by hand
            let in_window: Vec<&AccessRow> = rows
                .iter()
                .filter(|r| r.grant == g && r.verb != Verb::Drops && r.at > now - WINDOW_SECS)
                .collect();
            assert_eq!(s.calls, in_window.len() as u64, "{g} calls");
            assert_eq!(
                s.bytes_out,
                in_window.iter().map(|r| r.bytes_out).sum::<u64>(),
                "{g} bytes"
            );
            assert_eq!(
                s.refusals,
                in_window.iter().filter(|r| r.status >= 400).count() as u64,
                "{g}"
            );
            let docs: BTreeSet<&String> = in_window
                .iter()
                .filter(|r| matches!(r.verb, Verb::Read | Verb::Outline))
                .filter(|r| r.status < 400)
                .filter_map(|r| r.doc.as_ref())
                .collect();
            assert_eq!(s.distinct_docs, docs.len() as u64, "{g} docs");
        }
    }

    #[test]
    fn two_opens_of_one_directory_share_one_log_and_a_dropped_one_can_be_reopened() {
        let t = tempfile::tempdir().unwrap();
        let a = open(t.path(), 1 << 20, 4);
        let b = open(t.path(), 1 << 20, 4);
        assert!(Arc::ptr_eq(&a, &b));
        let s1 = a.append(read(10, "aaaaaaaa", "d1", 1)).unwrap().seq;
        let s2 = b.append(read(11, "aaaaaaaa", "d2", 1)).unwrap().seq;
        assert_eq!((s1, s2), (1, 2), "one seq counter");
        drop((a, b));
        let c = open(t.path(), 1 << 20, 4);
        assert_eq!(c.head_seq(), 2);
        assert_eq!(c.scan_since(0).unwrap().len(), 2);
    }
}
