//! Which user manager the terminals live under.
//!
//! The units of the terminals belong to `systemd --user`. It ends with the last
//! login of a user who does not linger, and takes them with it, while the machine
//! and its boot id go on. The daemon sees that only by the manager itself: another
//! one is there. `ping` names it ([`crate::wire::RunnerManager`]).

use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::runner::term_sessions::{process_start, start_ticks};
use crate::wire::RunnerManager;

/// The parent pid of a `stat` line: field 4, counted after the last `)`.
fn parent_pid(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// The manager this runner is a unit of: its parent, if that is a systemd other
/// than the machine's own. Read again for every answer, because a runner somebody
/// started by hand can change its parent.
pub fn current(proc_root: &Path) -> Option<RunnerManager> {
    let stat_of = |who: &str| std::fs::read_to_string(proc_root.join(who).join("stat")).ok();
    let pid = parent_pid(&stat_of("self")?).filter(|&pid| pid > 1)?;
    let stat = stat_of(&pid.to_string())?;
    let name = &stat[stat.find('(')? + 1..stat.rfind(')')?];
    if name != "systemd" {
        return None;
    }
    let since = process_start(&stat, proc_root)
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok());
    Some(RunnerManager {
        id: format!("{pid}:{}", start_ticks(&stat)?),
        since_unix: since,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stat(proc: &Path, dir: &str, pid: u32, name: &str, parent: u32, start: u64) {
        let dir = proc.join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let line =
            format!("{pid} ({name}) S {parent} 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 {start} 0");
        std::fs::write(dir.join("stat"), line).unwrap();
    }

    #[test]
    fn the_manager_is_the_parent_and_another_one_has_another_id() {
        let tmp = tempfile::tempdir().unwrap();
        let proc = tmp.path();
        assert_eq!(current(proc), None, "no such host file");
        stat(proc, "self", 800, "kb termd) x", 790, 60_000);
        assert_eq!(current(proc), None, "the parent is gone");
        stat(proc, "790", 790, "systemd", 1, 53_100);
        let first = current(proc).unwrap();
        assert_eq!(first.id, "790:53100");
        assert_eq!(first.since_unix, None, "the host does not say");
        std::fs::write(proc.join("stat"), "cpu  1 2\nbtime 1766500000\n").unwrap();
        assert!(current(proc).unwrap().since_unix.unwrap() > 1_766_500_000);
        // A restart of the runner alone.
        stat(proc, "self", 990, "kb-termd", 790, 70_000);
        assert_eq!(current(proc).unwrap().id, first.id);
        // The next login; the pid may well be the same.
        stat(proc, "790", 790, "systemd", 1, 99_000);
        assert_ne!(current(proc).unwrap().id, first.id);
    }

    #[test]
    fn a_shell_or_the_machines_own_systemd_is_no_user_manager() {
        let tmp = tempfile::tempdir().unwrap();
        let proc = tmp.path();
        stat(proc, "self", 800, "kb-termd", 700, 60_000);
        stat(proc, "700", 700, "bash", 1, 50_000);
        assert_eq!(current(proc), None);
        stat(proc, "self", 800, "kb-termd", 1, 60_000);
        stat(proc, "1", 1, "systemd", 0, 1);
        assert_eq!(current(proc), None);
    }
}
