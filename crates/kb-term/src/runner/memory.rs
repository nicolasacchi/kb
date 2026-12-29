//! Memory facts (BPH-S1): host pressure and every terminal's cgroup.
//!
//! Two kinds of reader live here.
//!
//! * Pure parsers over text (`memory.pressure`, `/proc/meminfo`,
//!   `memory.stat`, `memory.events`, `cpu.stat`, `/proc/<pid>/cgroup`), so
//!   fixture trees test them without a host dependency.
//! * The `memory` op ([`report`]) and the per-row facts of the listing
//!   ([`row_facts`]), which read through [`Roots`] (`/proc` and
//!   `/sys/fs/cgroup`, overridable on the runner config for tests).
//!
//! The cgroup of a terminal is NEVER a hard-coded path. It is resolved from
//! the live system: from `/proc/<pid>/cgroup` when a pid of the holder is
//! known, else beside the runner's own unit or in a slice right below. Either
//! way the last path component must be exactly `kb-term@<id>.service`, so a runner in
//! direct mode (where every process shares one cgroup) reports `facts: null`
//! instead of someone else's memory. A file that cannot be read (no
//! permission, a vanished unit) also degrades to `null`; no read here ever
//! fails the op.
//!
//! `systemd-oomd` acts on `/user.slice/memory.pressure` (`full avg10`), so
//! that is the host signal reported first; `/proc/pressure/memory` is shown
//! for display only.
//!
//! The same op says who loads the processor and the disks: [`super::load`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::runner::supervisor::Supervisor;
use crate::runner::tmux::Tmux;
use crate::runner::{load, records, Runner};
use crate::wire::{
    HostMemory, MemoryFacts, MemoryReport, Psi, TermCgroup, TermMemory, TermTmuxFacts,
};

/// Where `/proc`, the cgroup-v2 mount and the list of disks are.
#[derive(Debug, Clone)]
pub struct Roots {
    /// `/proc`.
    pub proc: PathBuf,
    /// `/sys/fs/cgroup`.
    pub cgroup: PathBuf,
    /// `/sys/block`.
    pub block: PathBuf,
}

impl Roots {
    /// The system's own.
    pub fn system() -> Self {
        Roots {
            proc: PathBuf::from("/proc"),
            cgroup: PathBuf::from("/sys/fs/cgroup"),
            block: PathBuf::from("/sys/block"),
        }
    }
}

/// Parse a `memory.pressure` / `/proc/pressure/memory` file. `None` when
/// neither a `some` nor a `full` line parses. A missing line reads as 0.
pub fn parse_psi(text: &str) -> Option<Psi> {
    let mut psi = Psi::default();
    let mut seen = false;
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let kind = words.next();
        let (mut a10, mut a60) = (None, None);
        for w in words {
            if let Some(v) = w.strip_prefix("avg10=") {
                a10 = v.parse::<f64>().ok();
            } else if let Some(v) = w.strip_prefix("avg60=") {
                a60 = v.parse::<f64>().ok();
            }
        }
        let (Some(a10), Some(a60)) = (a10, a60) else {
            continue;
        };
        match kind {
            Some("some") => {
                psi.some_avg10 = a10;
                psi.some_avg60 = a60;
                seen = true;
            }
            Some("full") => {
                psi.full_avg10 = a10;
                psi.full_avg60 = a60;
                seen = true;
            }
            _ => {}
        }
    }
    seen.then_some(psi)
}

/// The numbers of `/proc/meminfo` the op reports, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Meminfo {
    /// `MemTotal`.
    pub mem_total: Option<u64>,
    /// `MemAvailable`.
    pub mem_available: Option<u64>,
    /// `SwapTotal`.
    pub swap_total: Option<u64>,
    /// `SwapFree`.
    pub swap_free: Option<u64>,
}

/// Parse `/proc/meminfo` (values are in kB).
pub fn parse_meminfo(text: &str) -> Meminfo {
    let mut m = Meminfo::default();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let kb: Option<u64> = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        let bytes = kb.and_then(|k| k.checked_mul(1024));
        match key {
            "MemTotal" => m.mem_total = bytes,
            "MemAvailable" => m.mem_available = bytes,
            "SwapTotal" => m.swap_total = bytes,
            "SwapFree" => m.swap_free = bytes,
            _ => {}
        }
    }
    m
}

/// Swap in use as a percentage, `None` without swap.
pub fn swap_used_pct(total: u64, free: u64) -> Option<f64> {
    if total == 0 {
        return None;
    }
    let used = total.saturating_sub(free);
    Some(used as f64 * 100.0 / total as f64)
}

/// Parse a flat `key value` file (`memory.stat`, `memory.events`,
/// `cpu.stat`): one pair per line, non-numeric lines ignored.
pub fn parse_kv(text: &str) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if let (Some(k), Some(v)) = (it.next(), it.next()) {
            if let Ok(v) = v.parse::<u64>() {
                out.insert(k.to_string(), v);
            }
        }
    }
    out
}

/// The cgroup-v2 path of a process from the text of `/proc/<pid>/cgroup`
/// (the `0::<path>` line), without the leading slash. `None` on a v1-only
/// host or the root cgroup.
pub fn parse_cgroup_path(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix("0::"))
        .map(|p| p.trim().trim_start_matches('/').to_string())
        .filter(|p| !p.is_empty())
}

/// The unit name a terminal's holder runs under.
pub fn holder_unit(id: &str) -> String {
    format!("kb-term@{id}.service")
}

/// The cgroup directory of terminal `id`'s holder, given a pid that lives in
/// it. `None` unless the process's cgroup is exactly the holder's unit.
pub fn cgroup_dir_of_pid(roots: &Roots, pid: u32, id: &str) -> Option<PathBuf> {
    let text = std::fs::read_to_string(roots.proc.join(pid.to_string()).join("cgroup")).ok()?;
    let rel = parse_cgroup_path(&text)?;
    let unit = holder_unit(id);
    let last = rel.rsplit('/').next()?;
    if last != unit {
        return None;
    }
    let dir = roots.cgroup.join(&rel);
    dir.is_dir().then_some(dir)
}

/// The cgroup directory of terminal `id`'s holder without any pid, looked for
/// where the runner's own unit is. `None` when the runner's cgroup cannot be
/// read or no such unit directory exists.
pub fn cgroup_dir_beside_runner(roots: &Roots, id: &str) -> Option<PathBuf> {
    let text = std::fs::read_to_string(roots.proc.join("self").join("cgroup")).ok()?;
    let rel = parse_cgroup_path(&text)?;
    let parent = Path::new(&rel).parent()?;
    holder_dir_in(&roots.cgroup.join(parent), id)
}

/// The holder's unit in `slice`, the directory of the runner's unit, or in a
/// slice right below it: systemd puts the instances of a template into one of
/// their own (`app-kb\x2dterm.slice`), and its name is systemd's business.
pub fn holder_dir_in(slice: &Path, id: &str) -> Option<PathBuf> {
    let unit = holder_unit(id);
    let beside = slice.join(&unit);
    if beside.is_dir() {
        return Some(beside);
    }
    std::fs::read_dir(slice)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().as_encoded_bytes().ends_with(b".slice"))
        .map(|e| e.path().join(&unit))
        .find(|dir| dir.is_dir())
}

pub(crate) fn read(dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(name)).ok()
}

fn read_u64(dir: &Path, name: &str) -> Option<u64> {
    read(dir, name)?.trim().parse().ok()
}

/// Read one terminal's cgroup. `None` when `memory.current` cannot be read
/// (no permission, a unit that is gone); every other file is optional.
pub fn read_term_cgroup(dir: &Path) -> Option<TermCgroup> {
    let current = read_u64(dir, "memory.current")?;
    let stat = read(dir, "memory.stat").map(|t| parse_kv(&t));
    let stat_of = |k: &str| stat.as_ref().and_then(|s| s.get(k).copied());
    let events = read(dir, "memory.events").map(|t| parse_kv(&t));
    let psi = read(dir, "memory.pressure").and_then(|t| parse_psi(&t));
    let cpu = read(dir, "cpu.stat").map(|t| parse_kv(&t));
    Some(TermCgroup {
        memory: MemoryFacts {
            current_bytes: current,
            anon_bytes: stat_of("anon"),
            file_bytes: stat_of("file"),
            shmem_bytes: stat_of("shmem"),
            swap_bytes: read_u64(dir, "memory.swap.current"),
            peak_bytes: read_u64(dir, "memory.peak"),
            // The word `max` stands for no limit, and is no number.
            high_bytes: read_u64(dir, "memory.high"),
            max_bytes: read_u64(dir, "memory.max"),
            oom_kills: events.as_ref().and_then(|e| e.get("oom_kill").copied()),
            pids: read_u64(dir, "pids.current"),
        },
        pressure_some_avg10: psi.map(|p| p.some_avg10),
        pressure_full_avg10: psi.map(|p| p.full_avg10),
        cpu_usage_usec: cpu.and_then(|c| c.get("usage_usec").copied()),
    })
}

/// Host memory: user.slice and system pressure, meminfo, swap.
pub fn read_host(roots: &Roots) -> HostMemory {
    let user_slice =
        std::fs::read_to_string(roots.cgroup.join("user.slice").join("memory.pressure"))
            .ok()
            .and_then(|t| parse_psi(&t));
    let system = std::fs::read_to_string(roots.proc.join("pressure").join("memory"))
        .ok()
        .and_then(|t| parse_psi(&t));
    let info = std::fs::read_to_string(roots.proc.join("meminfo"))
        .map(|t| parse_meminfo(&t))
        .unwrap_or_default();
    HostMemory {
        user_slice,
        system,
        mem_total_bytes: info.mem_total,
        mem_available_bytes: info.mem_available,
        swap_total_bytes: info.swap_total,
        swap_free_bytes: info.swap_free,
        swap_used_pct: info
            .swap_total
            .zip(info.swap_free)
            .and_then(|(t, f)| swap_used_pct(t, f)),
        ..HostMemory::default()
    }
}

/// The memory facts of a listing row: its cgroup, found from the holder's
/// pane pid. `None` when it cannot be read.
pub fn row_facts(roots: &Roots, id: &str, pane_pid: Option<u32>) -> Option<MemoryFacts> {
    let dir = pane_pid.and_then(|p| cgroup_dir_of_pid(roots, p, id))?;
    read_term_cgroup(&dir).map(|c| c.memory)
}

/// Glyphs that frame or lead an input line without being typed text.
fn is_decoration(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '│' | '┃'
                | '|'
                | '>'
                | '❯'
                | '›'
                | '»'
                | '$'
                | '╭'
                | '╮'
                | '╰'
                | '╯'
                | '┌'
                | '┐'
                | '└'
                | '┘'
                | '─'
                | '▌'
                | '▐'
        )
}

/// Whether the input line holds no typed text: what stands LEFT of the
/// cursor on its row, with frames and prompt glyphs removed, is empty. Text
/// to the right of the cursor (a dim placeholder) does not count. Counting
/// characters instead of cells reads at least as far as the cursor, so a
/// wide character can only make this stricter, never hide a draft.
pub fn composer_empty(line: &str, cursor_x: usize) -> bool {
    line.chars().take(cursor_x).all(is_decoration)
}

/// The commands a harness's pane may show in the foreground: its own binary
/// and the interpreters it runs under. An operator shell, a pager or a
/// `tail -f` is none of these.
pub fn foreground_ok(harness: &str, command: &str) -> bool {
    let cmd = command.trim().rsplit('/').next().unwrap_or("");
    if cmd.is_empty() {
        return false;
    }
    let own = crate::profiles::table::row(harness).map(|r| r.bin);
    own == Some(cmd) || matches!(cmd, "node" | "nodejs" | "bun" | "deno")
}

/// Parsed output of [`tmux_facts_argv`]: the facts line, then the screen.
pub fn parse_tmux_facts(stdout: &str) -> TermTmuxFacts {
    let mut lines = stdout.lines();
    let mut facts = TermTmuxFacts::default();
    let Some(head) = lines.next() else {
        return facts;
    };
    let parts: Vec<&str> = head.split('\t').collect();
    if parts.len() < 5 {
        return facts;
    }
    facts.last_input_unix = parts[0].trim().parse().ok().filter(|t: &i64| *t > 0);
    facts.pane_command = Some(parts[1].trim().to_string()).filter(|c| !c.is_empty());
    facts.panes = parts[2].trim().parse().ok();
    let cursor_x: Option<usize> = parts[3].trim().parse().ok();
    let cursor_y: Option<usize> = parts[4].trim().parse().ok();
    let screen: Vec<&str> = lines.collect();
    facts.composer_empty = match (cursor_x, cursor_y) {
        (Some(x), Some(y)) => screen.get(y).map(|row| composer_empty(row, x)),
        _ => None,
    };
    facts
}

/// The one tmux command line that answers every tmux-derived fact: a
/// TAB-separated facts line, then the visible screen (no `-J`, so rows keep
/// their index).
pub fn tmux_facts_argv() -> Vec<&'static str> {
    vec![
        "display-message",
        "-p",
        "-t",
        "kb",
        "#{session_activity}\t#{pane_current_command}\t#{window_panes}\t#{cursor_x}\t#{cursor_y}",
        ";",
        "capture-pane",
        "-p",
        "-t",
        "kb",
    ]
}

/// Ask holder `id` for its tmux-derived facts: one process. `None` when the
/// holder does not answer.
pub async fn tmux_facts<S: Supervisor>(runner: &Runner<S>, id: &str) -> Option<TermTmuxFacts> {
    let sock = runner.holder_socket(id);
    let out = runner
        .tmux
        .run(&sock, &tmux_facts_argv(), Some(Duration::from_secs(3)))
        .await
        .ok()?;
    out.ok.then(|| parse_tmux_facts(&out.stdout))
}

/// The `memory` op: host memory plus one entry per live terminal.
/// `detail_ids` adds the tmux-derived facts for those terminals only (one
/// process each); without it nothing is spawned.
pub async fn report<S: Supervisor>(
    runner: &Runner<S>,
    detail_ids: Option<&[String]>,
) -> MemoryReport {
    let roots = runner.roots();
    let sdir = runner.sessions_dir();
    let mut ids: Vec<String> = std::fs::read_dir(&sdir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter_map(|n| n.strip_suffix(".sock").map(ToString::to_string))
                .filter(|id| crate::runner::ids::valid_id(id))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    let mut terms = Vec::with_capacity(ids.len());
    let mut dirs = Vec::with_capacity(ids.len());
    for id in ids {
        let dir = records::session_dir(&sdir, &id);
        // A terminal with a final exit record has ended; its leftover socket
        // is not a live holder.
        if records::read_exit(&dir).is_some_and(|r| r.info.state != crate::wire::ExitState::Pausing)
        {
            continue;
        }
        let launch = records::read_launch(&dir);
        let harness = launch
            .as_ref()
            .and_then(|l| crate::wire::Harness::parse(&l.harness));
        let dir = cgroup_dir_beside_runner(&roots, &id);
        let facts = dir.as_deref().and_then(read_term_cgroup);
        if let Some(dir) = dir {
            dirs.push((id.clone(), dir));
        }
        let wants_detail = detail_ids.is_some_and(|d| d.contains(&id));
        let tmux = if wants_detail {
            tmux_facts(runner, &id).await
        } else {
            None
        };
        terms.push(TermMemory {
            pause_auto: harness.is_some_and(|h| crate::profiles::pause_auto(h.as_str())),
            harness,
            started_unix: launch.as_ref().map(|l| l.started_unix),
            facts,
            viewers: u32::try_from(runner.viewer_slots(&id).await).unwrap_or(u32::MAX),
            pausing: runner.is_pausing(&id),
            tmux,
            id,
            cpu_cores: None,
            read_bps: None,
            write_bps: None,
            io_full_avg10: None,
        });
    }
    let mut host = read_host(&roots);
    let load = load::sample(&runner.load, roots, dirs).await;
    for t in &mut terms {
        if let Some(l) = load.terms.get(&t.id) {
            t.cpu_cores = l.rates.cpu_cores;
            t.read_bps = l.rates.read_bps;
            t.write_bps = l.rates.write_bps;
            t.io_full_avg10 = l.io_full_avg10;
        }
    }
    host.cpu = load.cpu;
    host.io = load.io;
    host.cpu_busy = load.cpu_busy;
    host.io_busy = load.io_busy;
    MemoryReport {
        at_unix: i64::try_from(crate::runner::kill::now_unix()).unwrap_or(0),
        host,
        terms,
        others: load.others,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PSI: &str = "some avg10=1.50 avg60=2.25 avg300=0.00 total=12345\nfull avg10=0.28 avg60=0.10 avg300=0.00 total=999\n";

    #[test]
    fn psi_parses_both_lines_and_rejects_garbage() {
        let p = parse_psi(PSI).unwrap();
        assert_eq!(p.some_avg10, 1.5);
        assert_eq!(p.some_avg60, 2.25);
        assert_eq!(p.full_avg10, 0.28);
        assert_eq!(p.full_avg60, 0.10);
        assert_eq!(parse_psi(""), None);
        assert_eq!(parse_psi("nonsense\n"), None);
        // A file with only `some` (cpu.pressure shape) still parses.
        let only = parse_psi("some avg10=3.00 avg60=4.00 avg300=0 total=1\n").unwrap();
        assert_eq!((only.some_avg10, only.full_avg10), (3.0, 0.0));
    }

    #[test]
    fn meminfo_values_are_bytes_and_swap_percent_is_derived() {
        let text = "MemTotal:       65536000 kB\nMemFree: 1 kB\nMemAvailable:   32768000 kB\nSwapTotal:      33554432 kB\nSwapFree:       27262976 kB\n";
        let m = parse_meminfo(text);
        assert_eq!(m.mem_total, Some(65_536_000 * 1024));
        assert_eq!(m.mem_available, Some(32_768_000 * 1024));
        let pct = swap_used_pct(m.swap_total.unwrap(), m.swap_free.unwrap()).unwrap();
        assert!((pct - 18.75).abs() < 0.01, "{pct}");
        assert_eq!(swap_used_pct(0, 0), None, "no swap, no percentage");
        assert_eq!(parse_meminfo("garbage"), Meminfo::default());
    }

    #[test]
    fn flat_key_value_files_parse_and_skip_other_lines() {
        let kv = parse_kv("anon 100\nfile 20\nweird x\nshmem 3\n");
        assert_eq!(kv.get("anon"), Some(&100));
        assert_eq!(kv.get("file"), Some(&20));
        assert_eq!(kv.get("shmem"), Some(&3));
        assert_eq!(kv.get("weird"), None);
    }

    #[test]
    fn a_cgroup_path_is_read_from_the_v2_line_only() {
        assert_eq!(
            parse_cgroup_path("0::/user.slice/user-1000.slice/user@1000.service/app.slice/kb-term@abcd1234.service\n").as_deref(),
            Some("user.slice/user-1000.slice/user@1000.service/app.slice/kb-term@abcd1234.service")
        );
        assert_eq!(parse_cgroup_path("0::/\n"), None);
        assert_eq!(parse_cgroup_path("12:memory:/x\n"), None);
    }

    /// A fixture host: `/proc/<pid>/cgroup`, `/proc/self/cgroup`, a cgroup
    /// tree with one holder unit and a user.slice pressure file.
    fn fixture(id: &str) -> (tempfile::TempDir, Roots, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let proc = root.path().join("proc");
        let cg = root.path().join("cg");
        let rel =
            format!("user.slice/user-1000.slice/user@1000.service/app.slice/kb-term@{id}.service");
        let unit = cg.join(&rel);
        std::fs::create_dir_all(&unit).unwrap();
        std::fs::create_dir_all(proc.join("4242")).unwrap();
        std::fs::write(proc.join("4242/cgroup"), format!("0::/{rel}\n")).unwrap();
        std::fs::create_dir_all(proc.join("self")).unwrap();
        std::fs::write(
            proc.join("self/cgroup"),
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/kb-termd.service\n",
        )
        .unwrap();
        std::fs::create_dir_all(proc.join("pressure")).unwrap();
        std::fs::write(proc.join("pressure/memory"), PSI).unwrap();
        std::fs::write(
            proc.join("meminfo"),
            "MemTotal: 1000 kB\nMemAvailable: 500 kB\nSwapTotal: 1000 kB\nSwapFree: 250 kB\n",
        )
        .unwrap();
        std::fs::write(
            cg.join("user.slice/memory.pressure"),
            "some avg10=61.00 avg60=40.00 avg300=1.00 total=1\nfull avg10=31.50 avg60=20.00 avg300=1.00 total=1\n",
        )
        .unwrap();
        std::fs::write(unit.join("memory.current"), "6000000000\n").unwrap();
        std::fs::write(unit.join("memory.peak"), "7000000000\n").unwrap();
        std::fs::write(unit.join("memory.swap.current"), "500\n").unwrap();
        std::fs::write(unit.join("memory.high"), "10000000000\n").unwrap();
        std::fs::write(unit.join("memory.max"), "max\n").unwrap();
        std::fs::write(
            unit.join("memory.stat"),
            "anon 5000000000\nfile 900\nshmem 7\n",
        )
        .unwrap();
        std::fs::write(
            unit.join("memory.events"),
            "low 0\nhigh 0\noom 1\noom_kill 1\n",
        )
        .unwrap();
        std::fs::write(unit.join("memory.pressure"), PSI).unwrap();
        std::fs::write(unit.join("cpu.stat"), "usage_usec 123456\nuser_usec 1\n").unwrap();
        std::fs::write(unit.join("pids.current"), "17\n").unwrap();
        std::fs::write(proc.join("pressure/io"), PSI).unwrap();
        let roots = Roots {
            proc,
            cgroup: cg,
            block: root.path().join("block"),
        };
        (root, roots, unit)
    }

    #[test]
    fn a_terminals_cgroup_is_resolved_from_a_pid_and_read_in_full() {
        let (_root, roots, unit) = fixture("abcd1234");
        assert_eq!(
            cgroup_dir_of_pid(&roots, 4242, "abcd1234"),
            Some(unit.clone())
        );
        let t = read_term_cgroup(&unit).unwrap();
        assert_eq!(t.memory.current_bytes, 6_000_000_000);
        assert_eq!(t.memory.anon_bytes, Some(5_000_000_000));
        assert_eq!(t.memory.file_bytes, Some(900));
        assert_eq!(t.memory.shmem_bytes, Some(7));
        assert_eq!(t.memory.swap_bytes, Some(500));
        assert_eq!(t.memory.peak_bytes, Some(7_000_000_000));
        assert_eq!(t.memory.high_bytes, Some(10_000_000_000));
        assert_eq!(t.memory.max_bytes, None, "no limit");
        assert_eq!(t.memory.oom_kills, Some(1));
        assert_eq!(t.memory.pids, Some(17));
        assert_eq!(t.pressure_full_avg10, Some(0.28));
        assert_eq!(t.cpu_usage_usec, Some(123_456));
        let facts = row_facts(&roots, "abcd1234", Some(4242)).unwrap();
        assert_eq!(facts, t.memory);
    }

    /// The path is resolved, never assumed: a pid in some OTHER cgroup (the
    /// direct supervisor's case) and the wrong id both read as `None`.
    #[test]
    fn a_pid_outside_the_holder_unit_yields_no_facts() {
        let (_root, roots, _unit) = fixture("abcd1234");
        assert_eq!(cgroup_dir_of_pid(&roots, 4242, "wxyz9876"), None);
        std::fs::write(
            roots.proc.join("4242/cgroup"),
            "0::/user.slice/user-1000.slice/session-3.scope\n",
        )
        .unwrap();
        assert_eq!(cgroup_dir_of_pid(&roots, 4242, "abcd1234"), None);
        assert_eq!(row_facts(&roots, "abcd1234", Some(4242)), None);
        assert_eq!(cgroup_dir_of_pid(&roots, 9999, "abcd1234"), None);
        assert_eq!(row_facts(&roots, "abcd1234", None), None);
    }

    #[test]
    fn the_sibling_lookup_finds_the_unit_beside_the_runner() {
        let (_root, roots, unit) = fixture("abcd1234");
        assert_eq!(
            cgroup_dir_beside_runner(&roots, "abcd1234"),
            Some(unit.clone())
        );
        assert_eq!(cgroup_dir_beside_runner(&roots, "nope0000"), None);

        // As systemd really lays them out: the instances of kb-term@ in a slice
        // of their own, with others beside it.
        let app = unit.parent().unwrap();
        let own = app.join(r"app-kb\x2dterm.slice");
        std::fs::create_dir_all(app.join(r"app-kb\x2dtap.slice")).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        let moved = own.join("kb-term@abcd1234.service");
        std::fs::rename(&unit, &moved).unwrap();
        assert_eq!(cgroup_dir_beside_runner(&roots, "abcd1234"), Some(moved));
        assert_eq!(cgroup_dir_beside_runner(&roots, "nope0000"), None);
    }

    /// An unreadable `memory.current` (no permission, a unit that went) is a
    /// null, never an error; optional files may be missing one by one.
    #[test]
    fn a_missing_memory_current_degrades_to_none_and_optional_files_to_absent() {
        let (_root, _roots, unit) = fixture("abcd1234");
        for optional in [
            "memory.stat",
            "memory.peak",
            "memory.events",
            "cpu.stat",
            "memory.pressure",
            "pids.current",
            "memory.swap.current",
        ] {
            std::fs::remove_file(unit.join(optional)).unwrap();
        }
        let t = read_term_cgroup(&unit).unwrap();
        assert_eq!(t.memory.current_bytes, 6_000_000_000);
        assert_eq!(t.memory.anon_bytes, None);
        assert_eq!(t.cpu_usage_usec, None);
        assert_eq!(t.pressure_full_avg10, None);
        std::fs::remove_file(unit.join("memory.current")).unwrap();
        assert_eq!(read_term_cgroup(&unit), None);
    }

    #[test]
    fn host_memory_reports_the_oomd_metric_first() {
        let (_root, roots, _unit) = fixture("abcd1234");
        let h = read_host(&roots);
        let us = h.user_slice.unwrap();
        assert_eq!((us.full_avg10, us.some_avg10), (31.5, 61.0));
        assert_eq!(h.system.unwrap().full_avg10, 0.28);
        assert_eq!(h.mem_available_bytes, Some(500 * 1024));
        assert_eq!(h.swap_used_pct, Some(75.0));
        // A host without PSI or meminfo degrades field by field.
        let bare = tempfile::tempdir().unwrap();
        let h = read_host(&Roots {
            proc: bare.path().join("p"),
            cgroup: bare.path().join("c"),
            block: bare.path().join("b"),
        });
        assert_eq!(h, HostMemory::default());
    }

    #[test]
    fn the_input_line_is_empty_when_only_frames_and_prompts_stand_left_of_the_cursor() {
        // Empty claude-style box, placeholder to the right of the cursor.
        assert!(composer_empty("│ > Try \"fix the tests\"      │", 4));
        assert!(composer_empty("╭──────────╮", 3));
        assert!(composer_empty("", 0));
        assert!(composer_empty("❯ ", 2));
        // Typed text left of the cursor.
        assert!(!composer_empty("│ > hello", 9));
        assert!(!composer_empty("$ ls -la", 8));
        // Text that stands right of the cursor is not a draft.
        assert!(composer_empty("> placeholder", 2));
    }

    #[test]
    fn the_foreground_command_must_be_the_harness_or_its_runtime() {
        assert!(foreground_ok("claude", "claude"));
        assert!(foreground_ok("claude", "node"));
        assert!(foreground_ok("omp", "bun"));
        assert!(foreground_ok("omp", "/usr/bin/omp"));
        for veto in ["bash", "zsh", "sh", "tail", "less", "vim", "", "ssh"] {
            assert!(!foreground_ok("claude", veto), "{veto}");
        }
        assert!(!foreground_ok("claude", "omp"), "another harness's binary");
        assert!(!foreground_ok("nosuch", "claude"));
    }

    #[test]
    fn tmux_facts_split_the_head_line_and_pick_the_cursor_row() {
        let out = "1700000000\tclaude\t1\t4\t2\nline zero\n  \n│ > \nbelow\n";
        let f = parse_tmux_facts(out);
        assert_eq!(f.last_input_unix, Some(1_700_000_000));
        assert_eq!(f.pane_command.as_deref(), Some("claude"));
        assert_eq!(f.panes, Some(1));
        assert_eq!(f.composer_empty, Some(true));
        // The cursor row holds a draft.
        let f = parse_tmux_facts("1700000000\tclaude\t1\t9\t0\n│ > hello\n");
        assert_eq!(f.composer_empty, Some(false));
        // A cursor row beyond the screen is unreadable, never "empty".
        let f = parse_tmux_facts("1\tclaude\t1\t4\t9\nonly\n");
        assert_eq!(f.composer_empty, None);
        // Garbage in, nothing out.
        assert_eq!(parse_tmux_facts(""), TermTmuxFacts::default());
        assert_eq!(parse_tmux_facts("a\tb\n"), TermTmuxFacts::default());
        // Activity 0 is "never", not 1970.
        assert_eq!(
            parse_tmux_facts("0\tclaude\t1\t0\t0\n").last_input_unix,
            None
        );
    }

    #[test]
    fn the_facts_command_is_one_chain_ending_in_the_screen_capture() {
        let argv = tmux_facts_argv();
        assert_eq!(argv.iter().filter(|a| **a == ";").count(), 1);
        assert_eq!(argv.last(), Some(&"kb"));
        assert!(!argv.contains(&"-J"), "joined lines would shift the rows");
    }

    /// The op over a fixture host: a live holder socket, a launch record, a
    /// final exit record on a second one (its leftover socket is not live).
    #[tokio::test]
    async fn the_memory_op_lists_live_terminals_and_skips_ended_ones() {
        use crate::runner::supervisor::fake::FakeSupervisor;
        let (_root, roots, _unit) = fixture("abcd1234");
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = crate::runner::config::RunnerConfig::test_config(
            tmp.path().join("run"),
            "/nonexistent/tmux".to_string(),
            PathBuf::from("/dev/null"),
        );
        cfg.proc_root = roots.proc.clone();
        cfg.cgroup_root = roots.cgroup.clone();
        cfg.block_root = roots.block.clone();
        let runner = Runner::with_supervisor(cfg, FakeSupervisor::new());
        let sdir = runner.sessions_dir();
        for id in ["abcd1234", "wxyz9876"] {
            std::fs::create_dir_all(sdir.join(id)).unwrap();
            std::fs::write(sdir.join(format!("{id}.sock")), b"").unwrap();
        }
        records::write_launch(
            &sdir.join("abcd1234"),
            &records::LaunchRecord {
                schema: records::LAUNCH_SCHEMA.to_string(),
                harness: "claude".to_string(),
                cwd: "/w".to_string(),
                started_unix: 1_700_000_000,
                resume_sid: None,
                renderer: None,
                look: None,
                own_theme: false,
            },
        )
        .unwrap();
        let mut ended = crate::wire::EndedInfo::new(
            crate::wire::ExitState::Done,
            crate::wire::EndReason::OomKill,
            crate::wire::EndedBy::Host,
        );
        ended.at_unix = Some(1);
        records::create_exit_exclusive(&sdir.join("wxyz9876"), &records::ExitRecord::new(ended))
            .unwrap();

        let rep = report(&runner, None).await;
        assert_eq!(rep.terms.len(), 1, "{:?}", rep.terms);
        let t = &rep.terms[0];
        assert_eq!(t.id, "abcd1234");
        assert_eq!(t.harness, Some(crate::wire::Harness::Claude));
        assert!(t.pause_auto, "claude is automatic-pause capable");
        assert_eq!(t.started_unix, Some(1_700_000_000));
        assert_eq!(
            t.facts.as_ref().unwrap().memory.current_bytes,
            6_000_000_000
        );
        assert_eq!((t.viewers, t.pausing), (0, false));
        assert!(t.tmux.is_none(), "no detail asked, no process started");
        assert_eq!(rep.host.user_slice.unwrap().full_avg10, 31.5);
        // The pressure is there at once; a rate needs a second reading.
        assert_eq!(rep.host.io.unwrap().some_avg10, 1.5);
        assert!(!rep.host.io_busy && !rep.host.cpu_busy);
        assert_eq!((t.cpu_cores, t.read_bps, t.write_bps), (None, None, None));
        assert!(rep.others.is_empty());
    }
}
