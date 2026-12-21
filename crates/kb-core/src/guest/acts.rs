//! The guest ACTS ledger (`kb-guest-acts/1`): what was DECIDED, not
//! what was read. Drop submitted / withdrawn / promoted / rejected /
//! restored, paused / resumed, observed token-store changes and ceiling
//! changes.
//!
//! One JSON object per line in `<dir>/acts.jsonl`, rotated into
//! `acts.<gen>.jsonl`. The first line of a file is a row itself (no header,
//! and no `schema` key on any line). Conventions follow the dispatch ledger:
//! ONE lock per [`ActsLedger`] (callers share one instance), `seq` minted
//! under that lock and dense, append = `O_APPEND` one line + `sync_all`, a
//! torn final line is skipped by readers and its seq is never minted again.
//!
//! There is NO guest-authored string in a row: no title, note, tag or body
//! field exists on [`Act`] (a test serialises a fully populated row and
//! checks the key set). Drop state and pause state are DERIVED from the rows
//! by [`drop_states`] and [`pause_state`]; nothing is stored.
//!
//! FAIL CLOSED: [`ActsLedger::open`] and [`ActsLedger::read_all`] return `Err`
//! when the ledger is unreadable OR damaged: an unlistable directory, a
//! complete-looking line that does not decode, a missing archive generation
//! or a duplicate `seq`. Only a torn fragment (a prefix of a row: not valid
//! JSON and not ending in `}`) is skipped, with its seq burned. A caller that
//! cannot derive the pause state must treat EVERYTHING as paused. A row of a
//! kind this binary does not know (written by a newer one) is kept as
//! [`ActKind::Unknown`] and reads as a global pause until a `*` resume.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::drops::id_ok;
use super::{
    archive_generation, archive_generations, clean_field, open_append_private, private_dir,
    read_text, seq_hint, sync_dir,
};
use crate::error::{Error, Result};

/// Production rotation threshold of the current file.
pub const ROTATE_BYTES: u64 = 8 * 1024 * 1024;

const STEM: &str = "acts";

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActKind {
    DropSubmitted,
    DropWithdrawn,
    DropPromoted,
    DropRejected,
    DropRestored,
    Paused,
    Resumed,
    GrantAppeared,
    GrantChanged,
    GrantRevoked,
    StoreDenied,
    StoreOk,
    CeilingChanged,
    /// A kind written by a newer binary. Never written by this one.
    #[serde(other)]
    Unknown,
}

/// Which door the act came through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    Spa,
    Api,
    Guest,
    Daemon,
    /// A door written by a newer binary. Never written by this one.
    #[serde(other)]
    Unknown,
}

/// One stored row. `seq` is first so a torn fragment still names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Act {
    pub seq: u64,
    pub at: i64,
    pub kind: ActKind,
    /// Who: an operator name, a token id (for `via: guest`) or `daemon`.
    pub by: String,
    pub via: Via,
    /// A token id, or `*` for every grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop: Option<String>,
    /// A short machine reason (`budget-bytes`, `manual`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The operator's one-line reason on a reject (shown to the guest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// The operator's own label of a grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kbs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_flag: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Vec<String>>,
}

/// A row to append: [`Act`] without its `seq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAct {
    pub at: i64,
    pub kind: ActKind,
    pub by: String,
    pub via: Via,
    pub grant: Option<String>,
    pub drop: Option<String>,
    pub why: Option<String>,
    pub reason: Option<String>,
    pub kb: Option<String>,
    pub rel: Option<String>,
    pub id: Option<String>,
    pub sha256: Option<String>,
    pub bytes: Option<u64>,
    pub label: Option<String>,
    pub kbs: Option<Vec<String>>,
    pub drop_flag: Option<bool>,
    pub expires: Option<i64>,
    pub refused: Option<Vec<String>>,
}

impl NewAct {
    /// A row with only the required fields; set the others on the result.
    pub fn new(at: i64, kind: ActKind, by: &str, via: Via) -> Self {
        Self {
            at,
            kind,
            by: by.to_string(),
            via,
            grant: None,
            drop: None,
            why: None,
            reason: None,
            kb: None,
            rel: None,
            id: None,
            sha256: None,
            bytes: None,
            label: None,
            kbs: None,
            drop_flag: None,
            expires: None,
            refused: None,
        }
    }
}

#[derive(Debug)]
struct Inner {
    next_seq: u64,
    generation: u32,
    tail_clean: bool,
}

/// The ledger of one daemon. Blocking API: async callers use
/// `spawn_blocking`. Share one instance so there is exactly one lock.
#[derive(Debug)]
pub struct ActsLedger {
    dir: PathBuf,
    rotate_bytes: u64,
    inner: Mutex<Inner>,
    /// Test seam: fail the next append after half a line landed.
    #[cfg(test)]
    inject_torn: Mutex<bool>,
}

/// Decode a ledger file. A torn fragment (not valid JSON, not ending in `}`)
/// is skipped and its seq hint kept; any other undecodable line means the
/// ledger is damaged and is an `Err`.
fn parse_lines(text: &str) -> Result<(Vec<Act>, u64)> {
    let mut rows = Vec::new();
    let mut hint = 0u64;
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Act>(line) {
            Ok(row) => {
                hint = hint.max(row.seq);
                rows.push(row);
            }
            Err(_) => {
                let torn = serde_json::from_str::<serde_json::Value>(line).is_err()
                    && !line.trim_end().ends_with('}');
                if !torn {
                    return Err(Error::Storage(format!(
                        "guest-acts-damaged: line {} does not decode",
                        n + 1
                    )));
                }
                hint = hint.max(seq_hint(line));
            }
        }
    }
    Ok((rows, hint))
}

fn field(s: &str, max: usize) -> String {
    clean_field(s, max)
}

fn opt(s: Option<String>, max: usize) -> Option<String> {
    s.map(|v| field(&v, max)).filter(|v| !v.is_empty())
}

impl ActsLedger {
    /// Open (creating the directory `0700`) with the production threshold.
    pub fn open(dir: &Path) -> Result<Self> {
        Self::open_with(dir, ROTATE_BYTES)
    }

    /// [`open`](Self::open) with the rotation threshold as a parameter.
    pub fn open_with(dir: &Path, rotate_bytes: u64) -> Result<Self> {
        private_dir(dir)?;
        let current = read_text(&dir.join("acts.jsonl"))?;
        let (_, cur_hint) = parse_lines(&current)?;
        let gens = archive_generations(dir, STEM)?;
        let newest = gens.last().copied().unwrap_or(0);
        let mut head = cur_hint;
        if head == 0 && newest > 0 {
            let text = read_text(&dir.join(format!("acts.{newest}.jsonl")))?;
            head = parse_lines(&text)?.1;
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            rotate_bytes,
            inner: Mutex::new(Inner {
                next_seq: head + 1,
                generation: newest + 1,
                tail_clean: current.is_empty() || current.ends_with('\n'),
            }),
            #[cfg(test)]
            inject_torn: Mutex::new(false),
        })
    }

    fn current(&self) -> PathBuf {
        self.dir.join("acts.jsonl")
    }

    /// Append one act: validate and clean its strings, mint `seq` under the
    /// lock, write one line and fsync. A validation failure writes nothing and
    /// burns nothing.
    ///
    /// On `Err` from the write or the fsync the act must be ASSUMED TO HAVE
    /// HAPPENED OR NOT: when `write_all` succeeded and `sync_all` failed the
    /// line may be on disk (and visible to the next read). The seq is burned
    /// either way. A caller must not retry blindly; it re-reads the ledger
    /// (or uses [`append_if`](Self::append_if)) to learn whether its act
    /// landed.
    pub fn append(&self, new: NewAct) -> Result<Act> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        self.append_locked(&mut inner, new)
    }

    /// Compare-and-append: append only when the head `seq` is still
    /// `expected_head` (checked under the lock). Pair it with
    /// [`transition_allowed`] on the state derived at `expected_head`.
    pub fn append_if(&self, expected_head: u64, new: NewAct) -> std::result::Result<Act, Conflict> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let head = inner.next_seq - 1;
        if head != expected_head {
            return Err(Conflict::HeadMoved { head });
        }
        self.append_locked(&mut inner, new)
            .map_err(Conflict::Failed)
    }

    fn append_locked(&self, inner: &mut Inner, new: NewAct) -> Result<Act> {
        if new.kind == ActKind::Unknown || new.via == Via::Unknown {
            return Err(Error::BadRequest("guest-act-unknown-kind".into()));
        }
        if matches!(new.kind, ActKind::Paused | ActKind::Resumed) {
            let ok = new.grant.as_deref().is_some_and(grant_ref_ok);
            if !ok {
                return Err(Error::BadRequest("guest-act-grant-required".into()));
            }
        }
        if let Some(d) = new.drop.as_deref() {
            if !id_ok(d) {
                return Err(Error::BadRequest("guest-act-drop-id".into()));
            }
        }
        let seq = inner.next_seq;
        let row = Act {
            seq,
            at: new.at,
            kind: new.kind,
            by: field(&new.by, 64),
            via: new.via,
            grant: opt(new.grant, 64),
            drop: new.drop,
            why: opt(new.why, 80),
            reason: opt(new.reason, 200),
            kb: opt(new.kb, 128),
            rel: opt(new.rel, 512),
            id: opt(new.id, 64),
            sha256: opt(new.sha256, 64),
            bytes: new.bytes,
            label: opt(new.label, 64),
            kbs: new.kbs.map(|v| v.iter().map(|k| field(k, 128)).collect()),
            drop_flag: new.drop_flag,
            expires: new.expires,
            refused: new
                .refused
                .map(|v| v.iter().map(|k| field(k, 128)).collect()),
        };
        let mut line = serde_json::to_string(&row)
            .map_err(|e| Error::BadRequest(format!("guest-act-encode: {e}")))?;
        line.push('\n');

        let cur = self.current();
        // Rotate before writing: the new row is the first line of the new
        // generation. An existing archive is never overwritten.
        if let Ok(meta) = std::fs::metadata(&cur) {
            if meta.len() > 0 && meta.len() >= self.rotate_bytes {
                let target = self.dir.join(format!("acts.{}.jsonl", inner.generation));
                if target.exists() {
                    return Err(Error::Storage(format!(
                        "guest-acts-archive-exists: generation {}",
                        inner.generation
                    )));
                }
                std::fs::rename(&cur, &target)?;
                sync_dir(&self.dir)?;
                inner.generation += 1;
                inner.tail_clean = true;
            }
        }
        let created = !cur.exists();
        let mut f = match open_append_private(&cur) {
            Ok(f) => f,
            Err(e) => {
                inner.tail_clean = false;
                return Err(e.into());
            }
        };
        if created {
            if let Err(e) = sync_dir(&self.dir) {
                inner.tail_clean = false;
                return Err(e.into());
            }
        }
        #[cfg(test)]
        let torn = std::mem::take(&mut *self.inject_torn.lock().unwrap_or_else(|p| p.into_inner()));
        let write = (|| -> std::io::Result<()> {
            if !inner.tail_clean {
                f.write_all(b"\n")?;
            }
            #[cfg(test)]
            if torn {
                f.write_all(&line.as_bytes()[..line.len() / 2])?;
                return Err(std::io::Error::other("injected write failure"));
            }
            f.write_all(line.as_bytes())?;
            f.sync_all()
        })();
        inner.next_seq = seq + 1;
        match write {
            Ok(()) => {
                inner.tail_clean = true;
                Ok(row)
            }
            Err(e) => {
                inner.tail_clean = false;
                Err(e.into())
            }
        }
    }

    /// Every row of every generation, in `seq` order. `Err` when the ledger
    /// cannot be read OR is damaged (see the module doc): the caller treats
    /// that as "everything paused". Takes the append lock, so it never
    /// interleaves with a rotation.
    pub fn read_all(&self) -> Result<Vec<Act>> {
        let _guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let gens = archive_generations(&self.dir, STEM)?;
        for (i, g) in gens.iter().enumerate() {
            if *g != i as u32 + 1 {
                return Err(Error::Storage(format!(
                    "guest-acts-damaged: archive generation {} is missing",
                    i + 1
                )));
            }
        }
        let mut out = Vec::new();
        for g in gens {
            out.extend(parse_lines(&read_text(&self.dir.join(format!("acts.{g}.jsonl")))?)?.0);
        }
        out.extend(parse_lines(&read_text(&self.current())?)?.0);
        out.sort_by_key(|a| a.seq);
        if out.windows(2).any(|w| w[0].seq == w[1].seq) {
            return Err(Error::Storage("guest-acts-damaged: duplicate seq".into()));
        }
        Ok(out)
    }

    /// The highest `seq` minted so far (0 for an empty ledger).
    pub fn head_seq(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .next_seq
            - 1
    }
}

/// Why [`ActsLedger::append_if`] did not append.
#[derive(Debug)]
pub enum Conflict {
    /// Another row landed since the caller read the ledger.
    HeadMoved { head: u64 },
    /// The append itself failed (see [`ActsLedger::append`]).
    Failed(Error),
}

/// A grant reference an act may carry: `*` or a token id (8 lowercase hex).
fn grant_ref_ok(g: &str) -> bool {
    g == "*"
        || (g.len() == 8
            && g.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// Is `name` one of this ledger's archive files?
pub fn is_archive_name(name: &str) -> bool {
    archive_generation(name, STEM).is_some()
}

// ---------------------------------------------------------------------------
// Derivation
// ---------------------------------------------------------------------------

/// Where a drop stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DropState {
    Pending,
    Promoted,
    Rejected,
    Withdrawn,
}

/// Who closed a drop, how and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Decided {
    pub at: i64,
    pub by: String,
    pub via: Via,
    pub reason: Option<String>,
}

/// Where a promoted drop went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Promoted {
    pub kb: Option<String>,
    pub rel: Option<String>,
    pub id: Option<String>,
}

/// The derived status of one drop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DropStatus {
    pub state: DropState,
    pub decided: Option<Decided>,
    pub promoted: Option<Promoted>,
    /// A reject that did not come through the gated SPA path: shown flagged,
    /// with a gated Restore.
    pub rejected_via_api: bool,
}

/// May a drop in state `current` (`None` = never submitted) take an act of
/// `kind`? Submitted only from nothing; withdrawn, promoted and rejected only
/// from pending; restored only from rejected. Kinds that are not drop acts
/// are not constrained here.
pub fn transition_allowed(current: Option<DropState>, kind: ActKind) -> bool {
    match kind {
        ActKind::DropSubmitted => current.is_none(),
        ActKind::DropWithdrawn | ActKind::DropPromoted | ActKind::DropRejected => {
            current == Some(DropState::Pending)
        }
        ActKind::DropRestored => current == Some(DropState::Rejected),
        _ => true,
    }
}

/// Fold the drop acts into one status per drop id, applied in `seq` order. A
/// row the transition table forbids ([`transition_allowed`]) is ignored, so a
/// late `drop-withdrawn` cannot undo a promotion. `drop-restored` returns a
/// rejected drop to pending and clears the decision.
/// Pure: the answer depends on `acts` alone.
pub fn drop_states(acts: &[Act]) -> BTreeMap<String, DropStatus> {
    let mut ordered: Vec<&Act> = acts.iter().collect();
    ordered.sort_by_key(|a| a.seq);
    let mut out: BTreeMap<String, DropStatus> = BTreeMap::new();
    for a in ordered {
        let Some(id) = a.drop.as_ref() else { continue };
        if !transition_allowed(out.get(id).map(|s| s.state), a.kind) {
            continue;
        }
        let decided = || Decided {
            at: a.at,
            by: a.by.clone(),
            via: a.via,
            reason: a.reason.clone(),
        };
        let status = match a.kind {
            ActKind::DropSubmitted | ActKind::DropRestored => DropStatus {
                state: DropState::Pending,
                decided: None,
                promoted: None,
                rejected_via_api: false,
            },
            ActKind::DropWithdrawn => DropStatus {
                state: DropState::Withdrawn,
                decided: Some(decided()),
                promoted: None,
                rejected_via_api: false,
            },
            ActKind::DropPromoted => DropStatus {
                state: DropState::Promoted,
                decided: Some(decided()),
                promoted: Some(Promoted {
                    kb: a.kb.clone(),
                    rel: a.rel.clone(),
                    id: a.id.clone(),
                }),
                rejected_via_api: false,
            },
            ActKind::DropRejected => DropStatus {
                state: DropState::Rejected,
                decided: Some(decided()),
                promoted: None,
                rejected_via_api: a.via == Via::Api,
            },
            _ => continue,
        };
        out.insert(id.clone(), status);
    }
    out
}

/// Who paused, when, why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PauseMark {
    pub at: i64,
    pub by: String,
    pub via: Via,
    pub why: String,
}

/// The pause state: one global mark and one mark per grant.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PauseView {
    pub all: Option<PauseMark>,
    pub grants: BTreeMap<String, PauseMark>,
}

/// Fold `paused` / `resumed` rows. `resumed` with grant `*` lifts only the
/// global mark; a grant paused on its own (by hand or by a budget) stays
/// paused until its own `resumed`. A `paused` row with no `grant` counts as
/// `*`; a `resumed` row with no `grant` is IGNORED (it must never lift the
/// global pause by omission).
///
/// A row of a kind this binary does not know ([`ActKind::Unknown`]) counts as
/// a GLOBAL pause mark that a later `resumed` for `*` clears: it was written
/// by a newer binary, this one cannot know what it meant, and "paused" is the
/// only safe reading.
pub fn pause_state(acts: &[Act]) -> PauseView {
    let mut ordered: Vec<&Act> = acts.iter().collect();
    ordered.sort_by_key(|a| a.seq);
    let mut view = PauseView::default();
    for a in ordered {
        let grant = a.grant.as_deref();
        match a.kind {
            ActKind::Unknown => {
                view.all = Some(PauseMark {
                    at: a.at,
                    by: a.by.clone(),
                    via: a.via,
                    why: "unknown-act".to_string(),
                });
            }
            ActKind::Paused => {
                let grant = grant.unwrap_or("*");
                let mark = PauseMark {
                    at: a.at,
                    by: a.by.clone(),
                    via: a.via,
                    why: a.why.clone().unwrap_or_default(),
                };
                if grant == "*" {
                    view.all = Some(mark);
                } else {
                    view.grants.insert(grant.to_string(), mark);
                }
            }
            ActKind::Resumed => {
                let Some(grant) = grant else { continue };
                if grant == "*" {
                    view.all = None;
                } else {
                    view.grants.remove(grant);
                }
            }
            _ => {}
        }
    }
    view
}

/// Is `grant` paused, by its own mark or the global one?
pub fn is_paused(view: &PauseView, grant: &str) -> bool {
    view.all.is_some() || view.grants.contains_key(grant)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn act(l: &ActsLedger, kind: ActKind, via: Via, f: impl FnOnce(&mut NewAct)) -> Act {
        let mut n = NewAct::new(1_000, kind, "op", via);
        f(&mut n);
        l.append(n).unwrap()
    }

    fn drop_act(l: &ActsLedger, kind: ActKind, via: Via, id: &str) -> Act {
        act(l, kind, via, |n| n.drop = Some(id.into()))
    }

    #[test]
    fn seq_is_dense_survives_reopen_and_rows_are_private() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("guest");
        let l = ActsLedger::open(&dir).unwrap();
        assert_eq!(l.head_seq(), 0);
        let a = drop_act(&l, ActKind::DropSubmitted, Via::Guest, "d-00000001");
        let b = drop_act(&l, ActKind::DropWithdrawn, Via::Guest, "d-00000001");
        assert_eq!((a.seq, b.seq, l.head_seq()), (1, 2, 2));
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(dir.join("acts.jsonl"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        drop(l);
        let l = ActsLedger::open(&dir).unwrap();
        assert_eq!(l.head_seq(), 2);
        let c = drop_act(&l, ActKind::DropRestored, Via::Spa, "d-00000001");
        assert_eq!(c.seq, 3);
        let seqs: Vec<u64> = l.read_all().unwrap().iter().map(|a| a.seq).collect();
        assert_eq!(seqs, vec![1, 2, 3]);
        // the first line of the file is a row itself: no schema header
        let first = std::fs::read_to_string(dir.join("acts.jsonl")).unwrap();
        assert!(first.starts_with("{\"seq\":1,"), "{first}");
        assert!(!first.contains("\"schema\""));
    }

    #[test]
    fn a_torn_last_line_is_ignored_and_its_seq_is_never_reused() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("g");
        let l = ActsLedger::open(&dir).unwrap();
        drop_act(&l, ActKind::DropSubmitted, Via::Guest, "d-00000001");
        // a crash mid-append leaves a fragment with no newline
        let p = dir.join("acts.jsonl");
        let mut s = std::fs::read_to_string(&p).unwrap();
        s.push_str("{\"seq\":2,\"at\":5,\"kind\":\"pau");
        std::fs::write(&p, s).unwrap();
        drop(l);
        let l = ActsLedger::open(&dir).unwrap();
        assert_eq!(l.read_all().unwrap().len(), 1, "the fragment is not a row");
        let next = drop_act(&l, ActKind::DropWithdrawn, Via::Guest, "d-00000001");
        assert_eq!(next.seq, 3, "seq 2 was burned by the fragment");
        let rows = l.read_all().unwrap();
        assert_eq!(rows.iter().map(|a| a.seq).collect::<Vec<_>>(), vec![1, 3]);
        // every line the next append produced is intact JSON
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.lines().last().unwrap().ends_with('}'));
    }

    #[test]
    fn a_failed_append_burns_its_seq() {
        let t = tempfile::tempdir().unwrap();
        let l = ActsLedger::open(&t.path().join("g")).unwrap();
        drop_act(&l, ActKind::DropSubmitted, Via::Guest, "d-00000001");
        *l.inject_torn.lock().unwrap() = true;
        let mut failing = NewAct::new(1, ActKind::Paused, "op", Via::Spa);
        failing.grant = Some("*".into());
        assert!(l.append(failing).is_err());
        let n = act(&l, ActKind::Paused, Via::Spa, |n| {
            n.grant = Some("*".into())
        });
        assert_eq!(n.seq, 3);
        let rows = l.read_all().unwrap();
        assert_eq!(rows.iter().map(|a| a.seq).collect::<Vec<_>>(), vec![1, 3]);
    }

    #[test]
    fn rotation_keeps_every_row_readable_and_seq_continues() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("g");
        let l = ActsLedger::open_with(&dir, 300).unwrap();
        for i in 0..12 {
            drop_act(
                &l,
                ActKind::DropSubmitted,
                Via::Guest,
                &format!("d-{i:08x}"),
            );
        }
        let archives: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| is_archive_name(n))
            .collect();
        assert!(archives.len() >= 2, "rotated: {archives:?}");
        let rows = l.read_all().unwrap();
        assert_eq!(
            rows.iter().map(|a| a.seq).collect::<Vec<_>>(),
            (1..=12).collect::<Vec<_>>()
        );
        drop(l);
        let l = ActsLedger::open_with(&dir, 300).unwrap();
        assert_eq!(l.head_seq(), 12);
        assert_eq!(
            drop_act(&l, ActKind::DropSubmitted, Via::Guest, "d-ffffffff").seq,
            13
        );
    }

    #[test]
    fn an_unreadable_ledger_file_is_an_error_not_an_empty_ledger() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("g");
        let l = ActsLedger::open(&dir).unwrap();
        drop_act(&l, ActKind::DropSubmitted, Via::Spa, "d-00000001");
        std::fs::remove_file(dir.join("acts.jsonl")).unwrap();
        std::fs::create_dir(dir.join("acts.jsonl")).unwrap();
        assert!(
            l.read_all().is_err(),
            "the caller must treat this as paused"
        );
    }

    #[test]
    fn no_row_has_a_field_for_guest_authored_text() {
        let full = Act {
            seq: 1,
            at: 2,
            kind: ActKind::DropPromoted,
            by: "op".into(),
            via: Via::Spa,
            grant: Some("deadbeef".into()),
            drop: Some("d-00000001".into()),
            why: Some("w".into()),
            reason: Some("r".into()),
            kb: Some("kb".into()),
            rel: Some("a/b.md".into()),
            id: Some("abc".into()),
            sha256: Some("0".repeat(64)),
            bytes: Some(3),
            label: Some("cloud-agent".into()),
            kbs: Some(vec!["a".into()]),
            drop_flag: Some(true),
            expires: Some(9),
            refused: Some(vec!["memory".into()]),
        };
        let v: serde_json::Value = serde_json::to_value(&full).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        let allow = [
            "at",
            "by",
            "bytes",
            "drop",
            "drop_flag",
            "expires",
            "grant",
            "id",
            "kb",
            "kbs",
            "kind",
            "label",
            "reason",
            "refused",
            "rel",
            "seq",
            "sha256",
            "via",
            "why",
        ];
        assert_eq!(keys, allow);
        for banned in ["title", "note", "tags", "body", "text", "content", "q"] {
            assert!(!keys.contains(&banned), "{banned}");
        }
    }

    #[test]
    fn append_cleans_strings_so_a_control_character_never_reaches_the_file() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("g");
        let l = ActsLedger::open(&dir).unwrap();
        let a = act(&l, ActKind::DropRejected, Via::Spa, |n| {
            n.drop = Some("d-00000001".into());
            n.reason = Some(format!("not\nok \u{202E}{}", "x".repeat(400)));
        });
        let r = a.reason.unwrap();
        assert!(!r.contains('\n') && !r.contains('\u{202E}'));
        assert_eq!(r.chars().count(), 200);
        assert_eq!(
            std::fs::read_to_string(dir.join("acts.jsonl"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }

    fn row(seq: u64, kind: ActKind, via: Via, drop: Option<&str>, grant: Option<&str>) -> Act {
        Act {
            seq,
            at: seq as i64 * 10,
            kind,
            by: "op".into(),
            via,
            grant: grant.map(str::to_string),
            drop: drop.map(str::to_string),
            why: None,
            reason: Some("because".into()),
            kb: Some("docs".into()),
            rel: Some("guest/x.md".into()),
            id: Some("abc".into()),
            sha256: None,
            bytes: None,
            label: None,
            kbs: None,
            drop_flag: None,
            expires: None,
            refused: None,
        }
    }

    #[test]
    fn drop_state_transitions_each_follow_the_last_act() {
        use ActKind::*;
        let d = Some("d-00000001");
        let st = |rows: &[Act]| drop_states(rows).remove("d-00000001").unwrap();
        let s = row(1, DropSubmitted, Via::Guest, d, None);
        assert_eq!(st(std::slice::from_ref(&s)).state, DropState::Pending);
        let w = st(&[s.clone(), row(2, DropWithdrawn, Via::Guest, d, None)]);
        assert_eq!(w.state, DropState::Withdrawn);
        assert_eq!(w.decided.as_ref().unwrap().via, Via::Guest);
        let p = st(&[s.clone(), row(2, DropPromoted, Via::Spa, d, None)]);
        assert_eq!(p.state, DropState::Promoted);
        assert_eq!(p.promoted.unwrap().rel.as_deref(), Some("guest/x.md"));
        let r = st(&[s.clone(), row(2, DropRejected, Via::Spa, d, None)]);
        assert_eq!((r.state, r.rejected_via_api), (DropState::Rejected, false));
        assert_eq!(r.decided.unwrap().reason.as_deref(), Some("because"));
        // reject -> restore -> promote
        let rows = [
            s.clone(),
            row(2, DropRejected, Via::Api, d, None),
            row(3, DropRestored, Via::Spa, d, None),
        ];
        let back = st(&rows);
        assert_eq!(back.state, DropState::Pending);
        assert!(back.decided.is_none() && !back.rejected_via_api && back.promoted.is_none());
        let mut rows = rows.to_vec();
        rows.push(row(4, DropPromoted, Via::Spa, d, None));
        assert_eq!(st(&rows).state, DropState::Promoted);
        // other drops and non-drop acts are untouched
        rows.push(row(5, DropSubmitted, Via::Guest, Some("d-00000002"), None));
        rows.push(row(6, Paused, Via::Spa, None, Some("*")));
        let all = drop_states(&rows);
        assert_eq!(all.len(), 2);
        assert_eq!(all["d-00000002"].state, DropState::Pending);
    }

    #[test]
    fn rejected_via_api_is_true_only_for_an_api_reject() {
        use ActKind::*;
        let d = Some("d-00000001");
        for (via, flag) in [
            (Via::Api, true),
            (Via::Spa, false),
            (Via::Daemon, false),
            (Via::Guest, false),
        ] {
            let rows = [
                row(1, DropSubmitted, Via::Guest, d, None),
                row(2, DropRejected, via, d, None),
            ];
            assert_eq!(
                drop_states(&rows)["d-00000001"].rejected_via_api,
                flag,
                "{via:?}"
            );
        }
    }

    #[test]
    fn derivation_applies_acts_in_seq_order_whatever_order_they_arrive() {
        use ActKind::*;
        let d = Some("d-00000001");
        let rows = vec![
            row(3, DropRestored, Via::Spa, d, None),
            row(1, DropSubmitted, Via::Guest, d, None),
            row(2, DropRejected, Via::Spa, d, None),
        ];
        assert_eq!(drop_states(&rows)["d-00000001"].state, DropState::Pending);
    }

    #[test]
    fn pause_all_plus_one_then_resume_all_leaves_the_one_paused() {
        use ActKind::*;
        let mut rows = vec![
            row(1, Paused, Via::Spa, None, Some("*")),
            row(2, Paused, Via::Daemon, None, Some("aaaaaaaa")),
        ];
        rows[1].why = Some("budget-bytes".into());
        let v = pause_state(&rows);
        assert!(is_paused(&v, "aaaaaaaa") && is_paused(&v, "bbbbbbbb"));
        rows.push(row(3, Resumed, Via::Spa, None, Some("*")));
        let v = pause_state(&rows);
        assert!(v.all.is_none());
        assert!(is_paused(&v, "aaaaaaaa"), "paused on its own, stays paused");
        assert!(!is_paused(&v, "bbbbbbbb"));
        assert_eq!(v.grants["aaaaaaaa"].why, "budget-bytes");
        assert_eq!(v.grants["aaaaaaaa"].via, Via::Daemon);
        rows.push(row(4, Resumed, Via::Spa, None, Some("aaaaaaaa")));
        assert!(!is_paused(&pause_state(&rows), "aaaaaaaa"));
        // a pause without a grant means everything (fail closed)
        let v = pause_state(&[row(1, Paused, Via::Api, None, None)]);
        assert!(v.all.is_some());
        // a global resume does not lift a per-grant pause made AFTER it either
        let v = pause_state(&[
            row(1, Paused, Via::Spa, None, Some("*")),
            row(2, Resumed, Via::Spa, None, Some("*")),
            row(3, Paused, Via::Spa, None, Some("cccccccc")),
        ]);
        assert!(is_paused(&v, "cccccccc") && !is_paused(&v, "dddddddd"));
    }

    fn seeded(dir: &Path) -> ActsLedger {
        let l = ActsLedger::open(dir).unwrap();
        drop_act(&l, ActKind::DropSubmitted, Via::Guest, "d-00000001");
        l
    }

    #[test]
    fn an_unlistable_ledger_directory_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        // not chmod (CI may run as root): the "directory" is a regular file
        let file = t.path().join("plain-file");
        std::fs::write(&file, "x").unwrap();
        assert!(archive_generations(&file, STEM).is_err());
        let l = seeded(&t.path().join("g"));
        std::fs::remove_dir_all(t.path().join("g")).unwrap();
        std::fs::write(t.path().join("g"), "x").unwrap();
        assert!(l.read_all().is_err());
    }

    #[test]
    fn a_complete_looking_bad_line_is_an_error_not_a_skipped_row() {
        for bad in [
            "{\"seq\":2,\"at\":1,\"kind\":\"paused\",\"by\":\"op\"}",
            "{\"seq\":2}",
            "null",
            "[1,2]",
            "{\"seq\":2,\"at\":\"x\"}",
            "not json at all}",
        ] {
            let t = tempfile::tempdir().unwrap();
            let dir = t.path().join("g");
            let l = seeded(&dir);
            let p = dir.join("acts.jsonl");
            let mut text = std::fs::read_to_string(&p).unwrap();
            text.push_str(bad);
            text.push('\n');
            std::fs::write(&p, text).unwrap();
            assert!(l.read_all().is_err(), "{bad}");
            assert!(ActsLedger::open(&dir).is_err(), "open: {bad}");
        }
    }

    #[test]
    fn a_torn_fragment_mid_file_is_still_skipped() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("g");
        let l = seeded(&dir);
        let p = dir.join("acts.jsonl");
        let mut text = std::fs::read_to_string(&p).unwrap();
        text.push_str("{\"seq\":2,\"at\":5,\"kind\":\"pau\n");
        std::fs::write(&p, text).unwrap();
        drop(l);
        let l = ActsLedger::open(&dir).unwrap();
        let next = drop_act(&l, ActKind::DropWithdrawn, Via::Guest, "d-00000001");
        assert_eq!(next.seq, 3);
        let seqs: Vec<u64> = l.read_all().unwrap().iter().map(|a| a.seq).collect();
        assert_eq!(seqs, vec![1, 3]);
    }

    #[test]
    fn a_row_from_a_newer_binary_pauses_everything_until_a_global_resume() {
        use ActKind::Resumed;
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("g");
        let l = seeded(&dir);
        let p = dir.join("acts.jsonl");
        let mut text = std::fs::read_to_string(&p).unwrap();
        text.push_str(
            "{\"seq\":2,\"at\":5,\"kind\":\"quarantine-grant\",\"by\":\"op\",\"via\":\"carrier-pigeon\",\"future\":1}\n",
        );
        std::fs::write(&p, text).unwrap();
        drop(l);
        let l = ActsLedger::open(&dir).unwrap();
        let rows = l.read_all().unwrap();
        assert_eq!(rows[1].kind, ActKind::Unknown);
        assert_eq!(rows[1].via, Via::Unknown);
        let v = pause_state(&rows);
        assert!(is_paused(&v, "aaaaaaaa"), "unknown row = global pause");
        // a grant resume does not lift it, a global resume does
        let mut more = rows.clone();
        more.push(row(3, Resumed, Via::Spa, None, Some("aaaaaaaa")));
        assert!(is_paused(&pause_state(&more), "bbbbbbbb"));
        more.push(row(4, Resumed, Via::Spa, None, Some("*")));
        assert!(!is_paused(&pause_state(&more), "bbbbbbbb"));
        // drop derivation ignores it; this binary never writes one
        assert_eq!(drop_states(&rows).len(), 1);
        assert!(l
            .append(NewAct::new(1, ActKind::Unknown, "op", Via::Spa))
            .is_err());
    }

    #[test]
    fn a_missing_archive_generation_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("g");
        let l = ActsLedger::open_with(&dir, 300).unwrap();
        for i in 0..12 {
            drop_act(
                &l,
                ActKind::DropSubmitted,
                Via::Guest,
                &format!("d-{i:08x}"),
            );
        }
        assert!(l.read_all().is_ok());
        std::fs::remove_file(dir.join("acts.1.jsonl")).unwrap();
        assert!(l.read_all().is_err(), "generation 1 is gone: rows are lost");
    }

    #[test]
    fn a_duplicate_seq_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("g");
        let l = seeded(&dir);
        let p = dir.join("acts.jsonl");
        let text = std::fs::read_to_string(&p).unwrap();
        std::fs::write(&p, format!("{text}{text}")).unwrap();
        assert!(l.read_all().is_err());
    }

    #[test]
    fn rotation_never_overwrites_an_existing_archive() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("g");
        let l = ActsLedger::open_with(&dir, 300).unwrap();
        let mut i = 0;
        while std::fs::metadata(dir.join("acts.jsonl")).map_or(0, |m| m.len()) < 300 {
            drop_act(
                &l,
                ActKind::DropSubmitted,
                Via::Guest,
                &format!("d-{i:08x}"),
            );
            i += 1;
        }
        let planted = dir.join("acts.1.jsonl");
        std::fs::write(&planted, "precious\n").unwrap();
        let before = l.head_seq();
        assert!(l
            .append(NewAct::new(1, ActKind::StoreOk, "op", Via::Daemon))
            .is_err());
        assert_eq!(std::fs::read_to_string(&planted).unwrap(), "precious\n");
        assert_eq!(l.head_seq(), before, "nothing was minted");
    }

    #[test]
    fn paused_and_resumed_require_an_explicit_grant_and_write_nothing_otherwise() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("g");
        let l = ActsLedger::open(&dir).unwrap();
        for kind in [ActKind::Paused, ActKind::Resumed] {
            for g in [
                None,
                Some(""),
                Some("ALL"),
                Some("abc"),
                Some("ABCDEF01"),
                Some("zzzzzzzz"),
            ] {
                let mut n = NewAct::new(1, kind, "op", Via::Spa);
                n.grant = g.map(str::to_string);
                assert!(l.append(n).is_err(), "{kind:?} {g:?}");
            }
            for g in ["*", "0a1b2c3d"] {
                let mut n = NewAct::new(1, kind, "op", Via::Spa);
                n.grant = Some(g.into());
                l.append(n).unwrap();
            }
        }
        assert_eq!(l.head_seq(), 4, "refusals burned no seq");
        assert_eq!(l.read_all().unwrap().len(), 4);
    }

    #[test]
    fn a_resumed_row_with_no_grant_does_not_lift_the_global_pause() {
        use ActKind::*;
        let v = pause_state(&[
            row(1, Paused, Via::Spa, None, Some("*")),
            row(2, Resumed, Via::Api, None, None),
        ]);
        assert!(v.all.is_some());
    }

    #[test]
    fn append_rejects_a_malformed_drop_id_instead_of_truncating_it() {
        let t = tempfile::tempdir().unwrap();
        let l = ActsLedger::open(&t.path().join("g")).unwrap();
        let long = format!("d-{}", "a".repeat(80));
        for bad in ["../x", "d-0A1B2C3D", long.as_str(), ""] {
            let mut n = NewAct::new(1, ActKind::DropSubmitted, "op", Via::Guest);
            n.drop = Some(bad.to_string());
            assert!(l.append(n).is_err(), "{bad:?}");
        }
        assert_eq!(l.head_seq(), 0);
    }

    #[test]
    fn append_if_compares_the_head_under_the_lock() {
        let t = tempfile::tempdir().unwrap();
        let l = seeded(&t.path().join("g"));
        let mk = || {
            let mut n = NewAct::new(1, ActKind::DropPromoted, "op", Via::Spa);
            n.drop = Some("d-00000001".into());
            n
        };
        match l.append_if(0, mk()) {
            Err(Conflict::HeadMoved { head }) => assert_eq!(head, 1),
            other => panic!("{other:?}"),
        }
        assert_eq!(l.head_seq(), 1, "a conflict writes nothing");
        assert_eq!(l.append_if(1, mk()).unwrap().seq, 2);
        assert!(matches!(
            l.append_if(1, mk()),
            Err(Conflict::HeadMoved { head: 2 })
        ));
    }

    #[test]
    fn the_transition_table_allows_only_the_documented_moves() {
        use ActKind::*;
        use DropState::*;
        let cases: &[(Option<DropState>, ActKind, bool)] = &[
            (None, DropSubmitted, true),
            (Some(Pending), DropSubmitted, false),
            (Some(Rejected), DropSubmitted, false),
            (None, DropWithdrawn, false),
            (Some(Pending), DropWithdrawn, true),
            (Some(Promoted), DropWithdrawn, false),
            (Some(Pending), DropPromoted, true),
            (Some(Rejected), DropPromoted, false),
            (Some(Promoted), DropPromoted, false),
            (Some(Withdrawn), DropPromoted, false),
            (Some(Pending), DropRejected, true),
            (Some(Promoted), DropRejected, false),
            (Some(Rejected), DropRestored, true),
            (Some(Pending), DropRestored, false),
            (Some(Promoted), DropRestored, false),
            (Some(Withdrawn), DropRestored, false),
            (None, DropRestored, false),
            (Some(Promoted), Paused, true),
        ];
        for (cur, kind, want) in cases {
            assert_eq!(transition_allowed(*cur, *kind), *want, "{cur:?} {kind:?}");
        }
    }

    #[test]
    fn the_fold_ignores_a_row_the_transition_table_forbids() {
        use ActKind::*;
        let d = Some("d-00000001");
        let rows = [
            row(1, DropSubmitted, Via::Guest, d, None),
            row(2, DropPromoted, Via::Spa, d, None),
            row(3, DropWithdrawn, Via::Guest, d, None),
            row(4, DropRejected, Via::Api, d, None),
            row(5, DropRestored, Via::Spa, d, None),
            row(6, DropSubmitted, Via::Guest, d, None),
        ];
        let st = &drop_states(&rows)["d-00000001"];
        assert_eq!(st.state, DropState::Promoted, "a late act cannot undo it");
        assert!(!st.rejected_via_api);
        // a promote of a drop that was never submitted does not create it
        assert!(drop_states(&[row(1, DropPromoted, Via::Spa, d, None)]).is_empty());
    }
}
