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
//! A logout does the same without a restart: the user manager the terminals live
//! under ends, and the next login starts another one. So the file also names the
//! manager, as the runner says it ([`Manager`]).
//!
//! The file holds what a ledger row holds: ids, a harness, a folder, a session
//! id, the operator's own label; and how it stood, in closed words and times (it
//! asks since then, something runs beside it, so much memory), for the page that
//! opens it again ([`super::restart`]). No text of a session. It says what runs on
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
    /// Since when it is over, only while nothing says why: its holder went, and
    /// nobody ended it. A machine that goes down takes the terminals first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over_unix: Option<i64>,
    /// Since when its agent asks the operator something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<i64>,
    /// A command or a helper ran beside the agent's turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub beside: bool,
    /// The memory it held, in steps of 100 MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem: Option<u64>,
    /// `session_id` was seen to run here. Without it the id is only the one the
    /// terminal was started with, and what that session said may be of another.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bound: bool,
}

/// How long before the last look a terminal may have gone without a reason and
/// still count as one the machine took with it.
const VANISHED_SECS: i64 = 120;

impl OpenTerm {
    /// It went for no known reason, shortly before `at` or after it.
    pub fn just_vanished(&self, at: i64) -> bool {
        self.over_unix
            .is_some_and(|gone| gone + VANISHED_SECS >= at)
    }

    /// The ledger row that ends it, with all a resume needs.
    pub fn ended_row(&self, reason: TermEndReason, by: TermEndedBy, end_at: i64, now: i64) -> Row {
        let mut row = Row::new(Kind::EndedSeen, &self.id, now);
        row.reason = Some(reason);
        row.by = Some(by);
        row.end_at = Some(end_at);
        row.harness = self.harness.clone();
        row.cwd = self.cwd.clone();
        row.session_id = self.session_id.clone();
        row.renderer = self.renderer.clone();
        row.started_unix = self.started_unix;
        row.label = self.label.clone();
        row.pinned = Some(self.pinned);
        row
    }
}

/// The file: the terminals that ran at `at`, the last time the runner answered,
/// under the boot `boot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenSet {
    pub schema: String,
    pub boot: String,
    pub at: i64,
    /// The user manager they ran under; `None` when the runner did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
    /// When the daemon stopped in order. Gone while one runs, so a file without
    /// it was left by a crash or a power cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_unix: Option<i64>,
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
            manager: None,
            stopped_unix: None,
            terms,
        }
    }

    /// Everything but the time is the same: nothing to write.
    pub fn says_the_same(&self, other: &OpenSet) -> bool {
        self.boot == other.boot
            && self.manager == other.manager
            && self.stopped_unix == other.stopped_unix
            && self.terms == other.terms
    }

    /// Whether what ran then can still run now: not under another boot, and not
    /// under another user manager. One that is not known proves nothing.
    pub fn is_of(&self, boot: &Boot, manager: Option<&Manager>) -> bool {
        let another = |m: &Manager| self.manager.as_ref().is_some_and(|was| *was != m.id);
        self.boot == boot.id && !manager.is_some_and(another)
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

    /// Replace the file whole. It is read after the machine went down, maybe
    /// without a warning, so the content is on the disk first.
    pub fn store(&self, paths: &KbPaths) -> Result<()> {
        let bytes = serde_json::to_vec(self)
            .map_err(|e| crate::Error::BadRequest(format!("term-open-encode: {e}")))?;
        crate::fsx::write_atomic_private_synced(&paths.term_open_file(), &bytes)
    }
}

/// One run of the user manager (`systemd --user`) the terminals are units of, as
/// the runner's `ping` says it. A restart of the runner keeps it; the last logout
/// of a user who does not linger ends it, and every terminal with it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Manager {
    /// Not the id of another one under the same boot. Compared, never read.
    pub id: String,
    /// When it began, if the host says.
    #[serde(default)]
    pub since_unix: Option<i64>,
}

impl Manager {
    /// `None`: the runner does not say, or is not under one.
    pub fn from_ping(data: &serde_json::Value) -> Option<Self> {
        let said: Self = serde_json::from_value(data.get("manager")?.clone()).ok()?;
        (1..=64).contains(&said.id.len()).then_some(said)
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

/// The ledger rows for the terminals that `before` names and the machine, or the
/// end of the login, took with it: none under the same boot and manager. Left out
/// are the ones whose end has another reason, the ones in `left_out` (they have a
/// holder now, or a person ended them), the ones the ledger already has as paused
/// or ended, and the ones removed since. Appending them twice changes nothing.
pub fn lost_rows(
    before: &OpenSet,
    boot: &Boot,
    manager: Option<&Manager>,
    left_out: &HashSet<String>,
    fold: &Folded,
    now: i64,
) -> Vec<Row> {
    if before.is_of(boot, manager) {
        return Vec::new();
    }
    // They ended before the new one began, and not before they were seen.
    let began = if before.boot == boot.id {
        manager.and_then(|m| m.since_unix)
    } else {
        boot.at_unix
    };
    let end_at = began.map_or(before.at, |at| at.max(before.at));
    before
        .terms
        .iter()
        .filter(|t| !t.over || t.just_vanished(before.at))
        .filter(|t| !left_out.contains(&t.id))
        .filter(|t| !fold.get(&t.id).is_some_and(|r| r.is_ended()))
        .filter(|t| fold.removed_at(&t.id).is_none_or(|at| at < before.at))
        .map(|t| {
            // It ran after its last resume, also when the clock went back since.
            let resumed = fold.get(&t.id).and_then(|r| r.resumed_at);
            let end_at = resumed.map_or(end_at, |at| end_at.max(at + 1));
            t.ended_row(TermEndReason::HostRestart, TermEndedBy::Host, end_at, now)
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
            ..OpenTerm::default()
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
            None,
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
            None,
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
        assert!(lost_rows(
            &before,
            &boot("boot-1", 10),
            None,
            &HashSet::new(),
            &fold,
            2_000
        )
        .is_empty());

        // One the runner lists, one the operator removed after the set was
        // written, one that was paused before the machine went.
        let mut fold = Folded::default();
        fold.apply(&Row::new(Kind::Remove, "bb", 1_010));
        let mut pause = Row::new(Kind::Pause, "cc", 1_020);
        pause.reason = Some(TermEndReason::PausedMemory);
        fold.apply(&pause);
        let listed = HashSet::from(["aa".to_string()]);
        let rows = lost_rows(&before, &boot("boot-2", 1_500), None, &listed, &fold, 1_600);
        assert!(rows.is_empty(), "{rows:?}");

        // One whose program had ended by itself.
        let mut over = term("dd");
        over.over = true;
        let before = OpenSet::new("boot-1", 1_000, vec![over]);
        let none = HashSet::new();
        assert!(lost_rows(&before, &boot("boot-2", 1_500), None, &none, &fold, 1_600).is_empty());
    }

    fn manager(id: &str, since: i64) -> Manager {
        Manager {
            id: id.to_string(),
            since_unix: Some(since),
        }
    }

    /// The terminals of a user who logs out end, and the kernel runs on.
    #[test]
    fn another_user_manager_ends_them_like_another_boot() {
        let mut before = OpenSet::new("boot-1", 1_000, vec![term("aa"), term("bb")]);
        before.manager = Some("790:5311".to_string());
        let there = HashSet::from(["bb".to_string()]);
        let lost = |before: &OpenSet, now: Option<&Manager>| {
            let same_boot = boot("boot-1", 10);
            let rows = lost_rows(before, &same_boot, now, &there, &Folded::default(), 2_000);
            rows.into_iter()
                .map(|r| (r.term, r.reason, r.end_at))
                .collect::<Vec<_>>()
        };
        let next = manager("912:9120", 1_500);
        let host = Some(TermEndReason::HostRestart);
        assert_eq!(
            lost(&before, Some(&next)),
            [("aa".into(), host, Some(1_500))]
        );
        // The same one, or a runner that does not say: nothing ended.
        assert!(lost(&before, Some(&manager("790:5311", 5))).is_empty());
        assert!(lost(&before, None).is_empty());
        // Nor when the file is from before the runner said it.
        before.manager = None;
        assert!(lost(&before, Some(&next)).is_empty());
    }

    #[test]
    fn a_manager_is_read_from_a_ping_and_nothing_else_is_one() {
        let read = |v: serde_json::Value| Manager::from_ping(&v);
        let said = read(serde_json::json!({
            "pong": true, "manager": {"id": "790:5311", "since_unix": 1_500, "later": 1},
        }));
        assert_eq!(said, Some(manager("790:5311", 1_500)));
        for odd in [
            serde_json::json!({"pong": true}),
            serde_json::json!({"manager": null}),
            serde_json::json!({"manager": {"id": ""}}),
            serde_json::json!({"manager": {"id": "x".repeat(65)}}),
        ] {
            assert_eq!(read(odd), None);
        }
    }

    /// A machine that goes down stops the terminals before the daemon, which can
    /// still see them go.
    #[test]
    fn one_that_vanished_right_before_the_end_is_lost_unless_something_explains_it() {
        let gone = |id: &str, over_unix: Option<i64>| OpenTerm {
            over: true,
            over_unix,
            ..term(id)
        };
        let before = OpenSet::new(
            "boot-1",
            1_000,
            vec![
                gone("ended", None),
                gone("just", Some(880)),
                gone("late", Some(1_003)),
                gone("long", Some(879)),
                gone("known", Some(990)),
            ],
        );
        let mut fold = Folded::default();
        let mut exit = Row::new(Kind::EndedSeen, "known", 995);
        exit.reason = Some(TermEndReason::OomKill);
        fold.apply(&exit);
        let now = boot("boot-2", 1_500);
        let rows = lost_rows(&before, &now, None, &HashSet::new(), &fold, 1_600);
        let ids: Vec<&str> = rows.iter().map(|r| r.term.as_str()).collect();
        assert_eq!(ids, ["just", "late"]);
    }

    /// An older daemon wrote the file, or reads it.
    #[test]
    fn what_is_new_in_the_file_is_optional() {
        let old = r#"{"schema":"kb-term-open/1","boot":"b","at":1,"terms":[{"id":"aa","pinned":false,"over":true}]}"#;
        let set: OpenSet = serde_json::from_str(old).unwrap();
        assert_eq!(
            (&set.manager, set.stopped_unix, set.terms[0].over_unix),
            (&None, None, None)
        );
        assert_eq!(serde_json::to_string(&set).unwrap(), old);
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
            None,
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
        let rows = lost_rows(
            &before,
            &boot("boot-2", 400),
            None,
            &HashSet::new(),
            &fold,
            1_600,
        );
        assert_eq!(rows[0].end_at, Some(1_000));
        fold.apply(&rows[0]);
        assert!(fold.get("aa").unwrap().is_ended());

        // Brought back by a clock that was ahead: an end before that is no end.
        fold.apply(&Row::new(Kind::Resume, "aa", 5_000));
        let none = HashSet::new();
        let rows = lost_rows(&before, &boot("boot-2", 1_500), None, &none, &fold, 1_600);
        assert_eq!(rows[0].end_at, Some(5_001));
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
        let but = |change: fn(&mut OpenSet)| {
            let mut other = later.clone();
            change(&mut other);
            !set.says_the_same(&other)
        };
        assert!(but(|s| s.manager = Some("790:5311".into())));
        assert!(but(|s| s.stopped_unix = Some(1_070)));
        assert!(but(|s| s.terms[0].over_unix = Some(1_050)));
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
