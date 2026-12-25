//! `kb-term-open/1`: which terminals run now, so that they can be offered again
//! after the machine restarted.
//!
//! A restart takes every holder and the runner's own notes with it (they live
//! on a tmpfs), and nobody tells the daemon. So the daemon keeps the set it saw
//! last in one small file, `<state>/term-open.json`, with the kernel's boot id.
//! A boot id that is not the present one proves that every terminal the file
//! names ended with the machine: [`lost_rows`] turns those into ordinary
//! `ended_seen` rows of the pause ledger ([`super::ledger`]), and from there on
//! they are listed, resumed, removed and swept like any other ended terminal.
//!
//! The file holds what a ledger row holds: ids, a harness, a folder, a session
//! id, the operator's own label. No text of a session. It says what runs on
//! THIS machine, so it is not packed into a backup.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::ledger::{is_recordable, Folded, Kind, Row};
use super::wire::{TermEndReason, TermEndedBy};
use crate::paths::KbPaths;
use crate::Result;

/// The schema string; a file with another one is not read.
pub const SCHEMA: &str = "kb-term-open/1";

/// One terminal that runs, with what a resume needs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenTerm {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    /// Its program ended. It is kept for what a resume needs until its end is
    /// on record, and a restart of the machine takes nothing from it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over: bool,
}

/// The file: the terminals that ran at `at`, under the boot `boot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenSet {
    pub schema: String,
    pub boot: String,
    pub at: i64,
    pub terms: Vec<OpenTerm>,
}

impl OpenSet {
    /// `terms` in any order.
    pub fn new(boot: &str, at: i64, mut terms: Vec<OpenTerm>) -> Self {
        terms.sort_by(|a, b| a.id.cmp(&b.id));
        Self {
            schema: SCHEMA.to_string(),
            boot: boot.to_string(),
            at,
            terms,
        }
    }

    /// The same terminals under the same boot: nothing to write.
    pub fn says_the_same(&self, other: &OpenSet) -> bool {
        self.boot == other.boot && self.terms == other.terms
    }

    pub fn get(&self, id: &str) -> Option<&OpenTerm> {
        self.terms.iter().find(|t| t.id == id)
    }

    /// The set of the last write; `None` when there is none that can be read.
    pub fn load(paths: &KbPaths) -> Option<Self> {
        let bytes = std::fs::read(paths.term_open_file()).ok()?;
        let set: OpenSet = match serde_json::from_slice(&bytes) {
            Ok(set) => set,
            Err(e) => {
                tracing::warn!(error = %e, "term-open.json cannot be read; it is written anew");
                return None;
            }
        };
        (set.schema == SCHEMA).then_some(set)
    }

    /// Replace the file whole.
    pub fn store(&self, paths: &KbPaths) -> Result<()> {
        let bytes = serde_json::to_vec(self)
            .map_err(|e| crate::Error::BadRequest(format!("term-open-encode: {e}")))?;
        crate::fsx::write_atomic_private(&paths.term_open_file(), &bytes)
    }
}

/// One run of the kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Boot {
    pub id: String,
    /// When it began, if the host says.
    pub at_unix: Option<i64>,
}

impl Boot {
    /// The run this process lives in; `None` on a host without `/proc`. A
    /// container reads its host's.
    pub fn current() -> Option<Self> {
        Self::read(Path::new("/proc"))
    }

    fn read(proc: &Path) -> Option<Self> {
        let id = std::fs::read_to_string(proc.join("sys/kernel/random/boot_id")).ok()?;
        let id = id.trim();
        if id.is_empty() {
            return None;
        }
        let at_unix = std::fs::read_to_string(proc.join("stat"))
            .ok()
            .and_then(|stat| {
                stat.lines()
                    .find_map(|l| l.strip_prefix("btime "))
                    .and_then(|v| v.trim().parse().ok())
            });
        Some(Self {
            id: id.to_string(),
            at_unix,
        })
    }
}

/// The ledger rows for the terminals that `before` names and the machine took
/// with it: none under the same boot. Left out are the ones that were over
/// already, the ones the runner lists, the ones the ledger already has as paused
/// or ended, and the ones removed since. Appending them twice changes nothing.
pub fn lost_rows(
    before: &OpenSet,
    boot: &Boot,
    listed: &HashSet<String>,
    fold: &Folded,
    now: i64,
) -> Vec<Row> {
    if before.boot == boot.id {
        return Vec::new();
    }
    // They ended before the new boot began, and not before they were seen.
    let end_at = boot.at_unix.map_or(before.at, |at| at.max(before.at));
    before
        .terms
        .iter()
        .filter(|t| !t.over && !listed.contains(&t.id))
        .filter(|t| !fold.get(&t.id).is_some_and(|r| r.is_ended()))
        .filter(|t| fold.removed_at(&t.id).is_none_or(|at| at < before.at))
        .map(|t| {
            let mut row = Row::new(Kind::EndedSeen, &t.id, now);
            row.reason = Some(TermEndReason::HostRestart);
            row.by = Some(TermEndedBy::Host);
            row.end_at = Some(end_at);
            row.harness = t.harness.clone();
            row.cwd = t.cwd.clone();
            row.session_id = t.session_id.clone();
            row.renderer = t.renderer.clone();
            row.started_unix = t.started_unix;
            row.label = t.label.clone();
            row.pinned = Some(t.pinned);
            row
        })
        // One that cannot be recorded must not hold up the others.
        .filter(is_recordable)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_pause::ledger::{Phase, TermPauseLedger};

    fn term(id: &str) -> OpenTerm {
        OpenTerm {
            id: id.to_string(),
            harness: Some("omp".to_string()),
            cwd: Some("/work/proj".to_string()),
            session_id: Some(format!("sess-{id}")),
            renderer: None,
            started_unix: Some(900),
            label: Some("tests".to_string()),
            pinned: true,
            over: false,
        }
    }

    fn boot(id: &str, at: i64) -> Boot {
        Boot {
            id: id.to_string(),
            at_unix: Some(at),
        }
    }

    fn paths(tmp: &Path) -> KbPaths {
        KbPaths::rooted_at(tmp, "smoke")
    }

    #[test]
    fn a_restart_makes_every_open_terminal_an_ended_one_that_can_be_resumed() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        let ledger = TermPauseLedger::open(&paths).unwrap();
        let before = OpenSet::new("boot-1", 1_000, vec![term("bb"), term("aa")]);
        let rows = lost_rows(
            &before,
            &boot("boot-2", 1_500),
            &HashSet::new(),
            &ledger.view(),
            1_600,
        );
        assert_eq!(rows.len(), 2);
        for row in rows {
            ledger.append(row).unwrap();
        }
        let rec = ledger.view().get("aa").cloned().unwrap();
        assert_eq!(rec.phase, Phase::Ended);
        assert_eq!(rec.label.as_deref(), Some("tests"));
        assert_eq!(rec.pinned, Some(true));
        let ended = rec.ended_wire().unwrap();
        assert_eq!(ended.reason, TermEndReason::HostRestart);
        assert_eq!(ended.by, TermEndedBy::Host);
        assert_eq!(ended.at_unix, 1_500);
        assert!(ended.resume.available);
        assert_eq!(ended.resume.resume_sid.as_deref(), Some("sess-aa"));
        // Asked again (the set could not be written): nothing is left to say.
        let again = lost_rows(
            &before,
            &boot("boot-2", 1_500),
            &HashSet::new(),
            &ledger.view(),
            1_700,
        );
        assert!(again.is_empty(), "{again:?}");
    }

    #[test]
    fn nothing_is_lost_under_the_same_boot_and_nothing_twice() {
        let before = OpenSet::new("boot-1", 1_000, vec![term("aa"), term("bb"), term("cc")]);
        let fold = Folded::default();
        assert!(lost_rows(&before, &boot("boot-1", 10), &HashSet::new(), &fold, 2_000).is_empty());

        // One the runner lists, one the operator removed after the set was
        // written, one that was paused before the machine went.
        let mut fold = Folded::default();
        fold.apply(&Row::new(Kind::Remove, "bb", 1_010));
        let mut pause = Row::new(Kind::Pause, "cc", 1_020);
        pause.reason = Some(TermEndReason::PausedMemory);
        fold.apply(&pause);
        let listed = HashSet::from(["aa".to_string()]);
        let rows = lost_rows(&before, &boot("boot-2", 1_500), &listed, &fold, 1_600);
        assert!(rows.is_empty(), "{rows:?}");

        // One whose program had ended by itself.
        let mut over = term("dd");
        over.over = true;
        let before = OpenSet::new("boot-1", 1_000, vec![over]);
        let none = HashSet::new();
        assert!(lost_rows(&before, &boot("boot-2", 1_500), &none, &fold, 1_600).is_empty());
    }

    #[test]
    fn one_that_cannot_be_recorded_does_not_hold_up_the_others() {
        let mut odd = term("aa");
        odd.cwd = Some("/work/two\nlines".to_string());
        let mut foreign = term("bb");
        foreign.id = "Not An Id".to_string();
        let before = OpenSet::new("boot-1", 1_000, vec![odd, foreign, term("cc")]);
        let rows = lost_rows(
            &before,
            &boot("boot-2", 1_500),
            &HashSet::new(),
            &Folded::default(),
            1_600,
        );
        let ids: Vec<&str> = rows.iter().map(|r| r.term.as_str()).collect();
        assert_eq!(ids, ["cc"]);
    }

    #[test]
    fn a_terminal_resumed_after_an_earlier_end_is_lost_with_the_machine() {
        let mut fold = Folded::default();
        fold.apply(&Row::new(Kind::Resume, "aa", 990));
        let before = OpenSet::new("boot-1", 1_000, vec![term("aa")]);
        // The new kernel's clock was behind: the end is never before the last look.
        let rows = lost_rows(&before, &boot("boot-2", 400), &HashSet::new(), &fold, 1_600);
        assert_eq!(rows[0].end_at, Some(1_000));
        fold.apply(&rows[0]);
        assert!(fold.get("aa").unwrap().is_ended());
    }

    #[test]
    fn the_file_is_private_and_read_back_and_a_broken_one_is_no_set() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths(tmp.path());
        std::fs::create_dir_all(&paths.state).unwrap();
        assert_eq!(OpenSet::load(&paths), None);
        let set = OpenSet::new("boot-1", 1_000, vec![term("bb"), term("aa")]);
        set.store(&paths).unwrap();
        assert_eq!(OpenSet::load(&paths), Some(set.clone()));
        let mode = std::fs::metadata(paths.term_open_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let later = OpenSet::new("boot-1", 1_060, vec![term("aa"), term("bb")]);
        assert!(set.says_the_same(&later), "only the time differs");
        for broken in [
            "{",
            "{\"schema\":\"kb-term-open/9\",\"boot\":\"b\",\"at\":1,\"terms\":[]}",
        ] {
            std::fs::write(paths.term_open_file(), broken).unwrap();
            assert_eq!(OpenSet::load(&paths), None);
        }
    }

    #[test]
    fn the_boot_is_read_from_the_host() {
        let tmp = tempfile::tempdir().unwrap();
        let proc = tmp.path();
        assert_eq!(Boot::read(proc), None, "no such host file");
        std::fs::create_dir_all(proc.join("sys/kernel/random")).unwrap();
        std::fs::write(proc.join("sys/kernel/random/boot_id"), "0f-1a\n").unwrap();
        assert_eq!(
            Boot::read(proc),
            Some(Boot {
                id: "0f-1a".to_string(),
                at_unix: None
            })
        );
        std::fs::write(
            proc.join("stat"),
            "cpu  1 2 3\nbtime 1766500000\nprocesses 7\n",
        )
        .unwrap();
        assert_eq!(Boot::read(proc).unwrap().at_unix, Some(1_766_500_000));
    }
}
