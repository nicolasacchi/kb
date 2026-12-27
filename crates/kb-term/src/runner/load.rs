//! Who loads the processor and the disks: a part of the `memory` op.
//!
//! The pressure files say THAT programs wait, not for whom. This module reads
//! what every terminal, every container and service of the system and the rest
//! of the user's programs have used so far, and makes rates of two readings.
//! There is no timer: the reading of the request before is the older one. The
//! first answer after a start has none, so it has no rates.
//!
//! Where the figures come from:
//!
//! * A terminal, and the user's other programs: `cpu.stat` of the cgroup, and
//!   for the disks the sum of `/proc/<pid>/io` over its processes. The user
//!   manager is not given the io controller, so there is no `io.stat` there.
//!   The kernel adds the figures of a process to its parent when that waits for
//!   it, so the sum stands when a child ends.
//! * Containers and services of the system: `cpu.stat` and `io.stat`. A read
//!   from an array is there twice, for the array and for its members: see
//!   `Disks`.
//!
//! No process is started, and a file that cannot be read is an absent figure.
//! Everything goes through [`Roots`], so fixture trees test it.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::runner::memory::{parse_cgroup_path, parse_kv, parse_psi, read, Roots};
use crate::wire::{LoadKind, OtherLoad, Psi};

/// Two requests closer than this get the same answer: a rate over a few
/// milliseconds says nothing.
const MIN_GAP: Duration = Duration::from_millis(250);
/// A reading older than this is no base for what happens now.
const MAX_AGE: Duration = Duration::from_secs(60);
/// The gap of the two readings that are taken in its place.
const SHORT_GAP: Duration = Duration::from_millis(500);

/// `some avg10` above which the disks are busy, and the same of the processor.
/// They are calm again below half of it.
const IO_BUSY: f64 = 40.0;
const CPU_BUSY: f64 = 50.0;

/// How many of the programs that are not terminals are named.
const MAX_OTHERS: usize = 8;

/// Commands that only start the program a container is there for.
const WRAPPERS: [&str; 7] = [
    "tini",
    "docker-init",
    "dumb-init",
    "catatonit",
    "sh",
    "bash",
    "dash",
];

/// Bytes a group of processes has read and written so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Disk {
    read: u64,
    written: u64,
    /// Processes whose figures cannot be read (another user's).
    hidden: usize,
}

#[derive(Debug, Clone, Copy)]
struct Counters {
    at: Instant,
    cpu_usec: Option<u64>,
    disk: Option<Disk>,
}

/// What a group uses per second. A figure is absent when it is not known.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rates {
    /// Cores in use.
    pub cpu_cores: Option<f64>,
    /// Bytes read from the disks per second.
    pub read_bps: Option<u64>,
    /// Bytes written to the disks per second.
    pub write_bps: Option<u64>,
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn sum<T: std::ops::Add<Output = T>>(a: Option<T>, b: Option<T>) -> Option<T> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a + b),
        (a, b) => a.or(b),
    }
}

impl Rates {
    fn between(old: &Counters, new: &Counters) -> Rates {
        let secs = new.at.saturating_duration_since(old.at).as_secs_f64();
        if secs <= 0.0 {
            return Rates::default();
        }
        // A counter that fell (a process left the group with its figures) and a
        // process whose figures only now can be read say nothing about the time
        // between the two readings.
        let cpu = old
            .cpu_usec
            .zip(new.cpu_usec)
            .and_then(|(old, new)| new.checked_sub(old));
        let disk = old
            .disk
            .zip(new.disk)
            .filter(|(old, new)| new.hidden >= old.hidden)
            .and_then(|(old, new)| {
                Some((
                    new.read.checked_sub(old.read)?,
                    new.written.checked_sub(old.written)?,
                ))
            });
        let per_sec = |bytes: u64| (bytes as f64 / secs).round() as u64;
        Rates {
            cpu_cores: cpu.map(|usec| round2(usec as f64 / 1e6 / secs)),
            read_bps: disk.map(|d| per_sec(d.0)),
            write_bps: disk.map(|d| per_sec(d.1)),
        }
    }

    fn plus(self, other: Rates) -> Rates {
        Rates {
            cpu_cores: sum(self.cpu_cores, other.cpu_cores).map(round2),
            read_bps: sum(self.read_bps, other.read_bps),
            write_bps: sum(self.write_bps, other.write_bps),
        }
    }

    fn disk(&self) -> f64 {
        self.read_bps.unwrap_or(0) as f64 + self.write_bps.unwrap_or(0) as f64
    }

    fn cores(&self) -> f64 {
        self.cpu_cores.unwrap_or(0.0)
    }
}

/// Which block device is made of which, by `major:minor`.
///
/// `io.stat` has a line for every device a request went through: an array or a
/// mapped volume AND the disks below it. A disk is therefore left out when a
/// device that stands on it is in the same file, or every byte would count
/// twice, and a byte written to a mirror three times. What a group does on a
/// plain partition of such a disk is lost with it: too little rather than too
/// much.
#[derive(Debug, Default)]
struct Disks {
    /// Everything below a device, at any depth.
    below: HashMap<String, HashSet<String>>,
    /// Devices in memory, and files used as one: the file's own disk counts.
    not_disks: HashSet<String>,
}

impl Disks {
    fn read(block: &Path) -> Disks {
        let mut devs: HashMap<String, String> = HashMap::new();
        for e in std::fs::read_dir(block).into_iter().flatten().flatten() {
            if let (Ok(name), Some(dev)) = (e.file_name().into_string(), read(&e.path(), "dev")) {
                devs.insert(name, dev.trim().to_string());
            }
        }
        // The disks right below `name`: `slaves` names partitions too, and
        // `io.stat` knows the disk of a partition only.
        let under = |name: &str| -> Vec<String> {
            std::fs::read_dir(block.join(name).join("slaves"))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter_map(|part| {
                    if devs.contains_key(&part) {
                        return Some(part);
                    }
                    devs.keys()
                        .find(|disk| block.join(disk).join(&part).is_dir())
                        .cloned()
                })
                .collect()
        };
        let mut disks = Disks::default();
        for (name, dev) in &devs {
            if ["loop", "ram", "zram"].iter().any(|p| name.starts_with(p)) {
                disks.not_disks.insert(dev.clone());
            }
            let mut below = HashSet::new();
            let mut todo = under(name);
            while let Some(next) = todo.pop() {
                if let Some(dev) = devs.get(&next) {
                    if below.insert(dev.clone()) {
                        todo.extend(under(&next));
                    }
                }
            }
            if !below.is_empty() {
                disks.below.insert(dev.clone(), below);
            }
        }
        disks
    }

    fn sum(&self, io_stat: &str) -> Disk {
        let lines = parse_io_stat(io_stat);
        let mut out = Disk::default();
        for (dev, read, written) in &lines {
            let counted = lines
                .iter()
                .any(|(top, ..)| self.below.get(*top).is_some_and(|b| b.contains(*dev)));
            if !counted && !self.not_disks.contains(*dev) {
                out.read += read;
                out.written += written;
            }
        }
        out
    }
}

/// The devices of an `io.stat` with the bytes read and written.
fn parse_io_stat(text: &str) -> Vec<(&str, u64, u64)> {
    text.lines()
        .filter_map(|line| {
            let mut dev = None;
            let mut read: Option<u64> = None;
            let mut written: Option<u64> = None;
            for word in line.split_whitespace() {
                match word.split_once('=') {
                    // Some kernels put devices without figures before the one
                    // the figures belong to, on its line.
                    None => dev = Some(word),
                    Some(("rbytes", v)) => read = v.parse().ok(),
                    Some(("wbytes", v)) => written = v.parse().ok(),
                    Some(_) => {}
                }
            }
            Some((dev?, read?, written?))
        })
        .collect()
}

/// `read_bytes` and `write_bytes` of a `/proc/<pid>/io`.
fn parse_proc_io(text: &str) -> Option<(u64, u64)> {
    let of = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.trim().parse::<u64>().ok())
    };
    Some((of("read_bytes:")?, of("write_bytes:")?))
}

/// Whether a process was no longer there when its file was read.
fn is_gone(e: &std::io::Error) -> bool {
    e.kind() == ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH)
}

/// What the processes of the cgroup `dir` have read and written, `pids` being
/// its `cgroup.procs`. `None` when none of them can be read.
fn disk_of_pids(proc: &Path, dir: &Path, mut pids: String) -> Option<Disk> {
    // A process that ends while this reads hands its figures to its parent,
    // which may have been read before: without a new start they would be missing
    // here and look like one big read in the next reading. Two new starts are
    // enough; a group that starts processes faster than that has small ones.
    for starts_left in (0..3).rev() {
        let mut sum = Disk::default();
        let mut seen = 0usize;
        let mut ended = false;
        for pid in pids.lines() {
            match std::fs::read_to_string(proc.join(pid.trim()).join("io")) {
                Ok(text) => match parse_proc_io(&text) {
                    Some((read, written)) => {
                        sum.read += read;
                        sum.written += written;
                        seen += 1;
                    }
                    None => sum.hidden += 1,
                },
                Err(e) if is_gone(&e) => {
                    ended = true;
                    if starts_left > 0 {
                        break;
                    }
                }
                Err(_) => sum.hidden += 1,
            }
        }
        if !ended || starts_left == 0 {
            return (seen > 0).then_some(sum);
        }
        pids = read(dir, "cgroup.procs")?;
    }
    None
}

fn cpu_usec(dir: &Path) -> Option<u64> {
    parse_kv(&read(dir, "cpu.stat")?).get("usage_usec").copied()
}

/// The directories right below `dir`, with their names.
fn child_dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Who {
    /// A terminal, by its id.
    Term(String),
    Other(LoadKind),
}

#[derive(Debug, Clone)]
struct Group {
    who: Who,
    counters: Counters,
    io_full_avg10: Option<f64>,
}

/// Everything read at one time, by cgroup directory.
#[derive(Debug, Default)]
struct Reading {
    groups: HashMap<PathBuf, Group>,
    cpu: Option<Psi>,
    io: Option<Psi>,
}

/// The cgroup of everything the runner's user runs. `None` when the runner is
/// not in one.
fn user_slice(roots: &Roots) -> Option<PathBuf> {
    let rel = parse_cgroup_path(&read(&roots.proc.join("self"), "cgroup")?)?;
    let mut parts = rel.split('/');
    let (users, user) = (parts.next()?, parts.next()?);
    (users == "user.slice" && user.starts_with("user-") && user.ends_with(".slice"))
        .then(|| roots.cgroup.join(users).join(user))
}

/// Every cgroup of the user with processes in it, but the terminals.
fn read_own(roots: &Roots, groups: &mut HashMap<PathBuf, Group>) {
    let mut todo: Vec<(PathBuf, bool)> = user_slice(roots)
        .into_iter()
        .map(|dir| (dir, false))
        .collect();
    while let Some((dir, counted)) = todo.pop() {
        let pids = read(&dir, "cgroup.procs").unwrap_or_default();
        let runs = !pids.trim().is_empty();
        todo.extend(
            child_dirs(&dir)
                .into_iter()
                .filter(|(name, _)| !name.starts_with("kb-term@"))
                .map(|(_, child)| (child, counted || runs)),
        );
        if runs {
            let counters = Counters {
                at: Instant::now(),
                // The CPU time of a cgroup has that of the ones below in it.
                cpu_usec: if counted { None } else { cpu_usec(&dir) },
                disk: disk_of_pids(&roots.proc, &dir, pids),
            };
            groups.insert(
                dir,
                Group {
                    who: Who::Other(LoadKind::Own),
                    counters,
                    io_full_avg10: None,
                },
            );
        }
    }
}

fn is_container(unit: &str) -> bool {
    unit.ends_with(".scope")
        && ["docker-", "libpod-", "crio-", "cri-containerd-"]
            .iter()
            .any(|p| unit.starts_with(p))
}

/// The containers and services of the system. The instances of a template
/// stand in a slice of their own, one level down.
fn read_system(roots: &Roots, groups: &mut HashMap<PathBuf, Group>) {
    let disks = Disks::read(&roots.block);
    let mut units = child_dirs(&roots.cgroup.join("system.slice"));
    let nested: Vec<_> = units
        .iter()
        .filter(|(name, _)| name.ends_with(".slice"))
        .flat_map(|(_, dir)| child_dirs(dir))
        .collect();
    units.extend(nested);
    for (name, dir) in units {
        let kind = if is_container(&name) {
            LoadKind::Container
        } else if name.ends_with(".service") || name.ends_with(".scope") {
            LoadKind::Service
        } else {
            continue;
        };
        let counters = Counters {
            at: Instant::now(),
            cpu_usec: cpu_usec(&dir),
            disk: read(&dir, "io.stat").map(|t| disks.sum(&t)),
        };
        groups.insert(
            dir,
            Group {
                who: Who::Other(kind),
                counters,
                io_full_avg10: None,
            },
        );
    }
}

fn read_all(roots: &Roots, terms: &[(String, PathBuf)]) -> Reading {
    let waits = roots.proc.join("pressure");
    let pressure = |what: &str| read(&waits, what).and_then(|text| parse_psi(&text));
    let mut groups = HashMap::new();
    for (id, dir) in terms {
        let counters = Counters {
            at: Instant::now(),
            cpu_usec: cpu_usec(dir),
            disk: read(dir, "cgroup.procs").and_then(|p| disk_of_pids(&roots.proc, dir, p)),
        };
        groups.insert(
            dir.clone(),
            Group {
                who: Who::Term(id.clone()),
                counters,
                io_full_avg10: read(dir, "io.pressure")
                    .and_then(|t| parse_psi(&t))
                    .map(|p| p.full_avg10),
            },
        );
    }
    read_own(roots, &mut groups);
    read_system(roots, &mut groups);
    Reading {
        groups,
        cpu: pressure("cpu"),
        io: pressure("io"),
    }
}

/// What one terminal uses.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TermLoad {
    /// CPU and disk.
    pub rates: Rates,
    /// `io.pressure` `full avg10` of its cgroup.
    pub io_full_avg10: Option<f64>,
}

/// The answer: the pressure of the host and who causes it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Load {
    /// `/proc/pressure/cpu`.
    pub cpu: Option<Psi>,
    /// `/proc/pressure/io`.
    pub io: Option<Psi>,
    /// Programs wait for the processor.
    pub cpu_busy: bool,
    /// Programs wait for the disks.
    pub io_busy: bool,
    /// By terminal id.
    pub terms: HashMap<String, TermLoad>,
    /// The heaviest of the rest, the heaviest first.
    pub others: Vec<OtherLoad>,
}

/// Whether `psi` is busy, given what was said of it last: it becomes busy above
/// `limit` and calm below half of it, so a figure at the limit does not flicker.
fn is_busy(was: bool, psi: Option<Psi>, limit: f64) -> bool {
    psi.is_some_and(|p| {
        if was {
            p.some_avg10 >= limit / 2.0
        } else {
            p.some_avg10 > limit
        }
    })
}

/// The name of a container: the command of its first process that is more than
/// a wrapper. A process may call itself anything, so only plain characters pass.
fn container_name(roots: &Roots, dir: &Path) -> String {
    let pids_in = |dir: &Path| read(dir, "cgroup.procs").filter(|t| !t.trim().is_empty());
    let pids = pids_in(dir)
        .or_else(|| child_dirs(dir).iter().find_map(|(_, d)| pids_in(d)))
        .unwrap_or_default();
    let names: Vec<String> = pids
        .lines()
        .take(8)
        .filter_map(|pid| read(&roots.proc.join(pid.trim()), "comm"))
        .map(|text| {
            let plain = |c: &char| c.is_ascii_graphic() || *c == ' ';
            text.chars().filter(plain).collect::<String>()
        })
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    names
        .iter()
        .find(|n| !WRAPPERS.contains(&n.as_str()) && !n.starts_with("s6-"))
        .or(names.first())
        .cloned()
        .unwrap_or_default()
}

fn name_of(roots: &Roots, kind: LoadKind, dir: &Path) -> String {
    match kind {
        LoadKind::Container => container_name(roots, dir),
        LoadKind::Service => {
            let unit = dir.file_name().unwrap_or_default().to_string_lossy();
            unit.trim_end_matches(".service")
                .trim_end_matches(".scope")
                .to_string()
        }
        LoadKind::Own | LoadKind::Unknown => String::new(),
    }
}

/// The heaviest of `others`, by their share of the disks or of the processor,
/// whichever is bigger. One that uses nothing is not there.
fn heaviest(roots: &Roots, mut others: Vec<(LoadKind, &Path, Rates)>) -> Vec<OtherLoad> {
    let all_disk: f64 = others.iter().map(|o| o.2.disk()).sum();
    let all_cores: f64 = others.iter().map(|o| o.2.cores()).sum();
    let share = |part: f64, all: f64| if all > 0.0 { part / all } else { 0.0 };
    let weight = |r: &Rates| share(r.disk(), all_disk).max(share(r.cores(), all_cores));
    others.retain(|o| weight(&o.2) > 0.0);
    others.sort_by(|a, b| {
        weight(&b.2)
            .total_cmp(&weight(&a.2))
            .then_with(|| a.1.cmp(b.1))
    });
    others.truncate(MAX_OTHERS);
    others
        .into_iter()
        .map(|(kind, dir, rates)| OtherLoad {
            kind,
            name: name_of(roots, kind, dir),
            cpu_cores: rates.cpu_cores,
            read_bps: rates.read_bps,
            write_bps: rates.write_bps,
        })
        .collect()
}

/// The answer made of two readings, `was` being the last verdict on the
/// processor and the disks.
fn compare(roots: &Roots, old: Option<&Reading>, was: (bool, bool), new: &Reading) -> Load {
    let mut terms = HashMap::new();
    let mut others = Vec::new();
    let mut own = Rates::default();
    for (dir, group) in &new.groups {
        let rates = old
            .and_then(|o| o.groups.get(dir))
            .map(|o| Rates::between(&o.counters, &group.counters))
            .unwrap_or_default();
        match &group.who {
            Who::Term(id) => {
                let io_full_avg10 = group.io_full_avg10;
                terms.insert(
                    id.clone(),
                    TermLoad {
                        rates,
                        io_full_avg10,
                    },
                );
            }
            Who::Other(LoadKind::Own) => own = own.plus(rates),
            Who::Other(kind) => others.push((*kind, dir.as_path(), rates)),
        }
    }
    others.push((LoadKind::Own, Path::new(""), own));
    Load {
        cpu: new.cpu,
        io: new.io,
        cpu_busy: is_busy(was.0, new.cpu, CPU_BUSY),
        io_busy: is_busy(was.1, new.io, IO_BUSY),
        terms,
        others: heaviest(roots, others),
    }
}

#[derive(Debug)]
struct Last {
    taken: Instant,
    reading: Reading,
    load: Load,
}

/// What the runner keeps between two requests.
#[derive(Debug, Default)]
pub struct LoadState {
    last: tokio::sync::Mutex<Option<Last>>,
}

/// Read who loads the host. `terms` are the live terminals and their cgroups.
/// Takes half a second when the last reading is too old to compare with.
pub async fn sample(state: &LoadState, roots: Roots, terms: Vec<(String, PathBuf)>) -> Load {
    // Held to the end: a second asker waits and gets this answer.
    let mut last = state.last.lock().await;
    if let Some(l) = last.as_ref().filter(|l| l.taken.elapsed() < MIN_GAP) {
        return l.load.clone();
    }
    let too_old = last.as_ref().is_some_and(|l| l.taken.elapsed() > MAX_AGE);
    let inputs = Arc::new((roots, terms));
    // Off the async workers: `/proc/<pid>/io` waits for a program that is just
    // being started, and a loaded host starts them slowly.
    let take = || {
        let inputs = Arc::clone(&inputs);
        async move {
            tokio::task::spawn_blocking(move || read_all(&inputs.0, &inputs.1))
                .await
                .unwrap_or_default()
        }
    };
    let first = take().await;
    let (old, was, reading) = match last.take() {
        None => (None, (false, false), first),
        Some(_) if too_old => {
            tokio::time::sleep(SHORT_GAP).await;
            (Some(first), (false, false), take().await)
        }
        Some(l) => (Some(l.reading), (l.load.cpu_busy, l.load.io_busy), first),
    };
    let load = compare(&inputs.0, old.as_ref(), was, &reading);
    *last = Some(Last {
        taken: Instant::now(),
        reading,
        load: load.clone(),
    });
    load
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "user.slice/user-1000.slice";
    const MB: u64 = 1024 * 1024;

    /// A host with nothing in it but the runner.
    struct Host {
        _dir: tempfile::TempDir,
        roots: Roots,
    }

    impl Host {
        fn new() -> Host {
            let dir = tempfile::tempdir().unwrap();
            let at = |name: &str| dir.path().join(name);
            let host = Host {
                roots: Roots {
                    proc: at("proc"),
                    cgroup: at("cg"),
                    block: at("block"),
                },
                _dir: dir,
            };
            let own = format!("0::/{USER}/user@1000.service/app.slice/kb-termd.service\n");
            put(&host.roots.proc.join("self/cgroup"), &own);
            host
        }

        fn pressure(&self, what: &str, some: f64) {
            let text = format!("some avg10={some:.2} avg60=1.00 avg300=0.00 total=1\n");
            put(&self.roots.proc.join("pressure").join(what), &text);
        }

        /// A process with these bytes read and written.
        fn pid(&self, pid: u32, read: u64, written: u64) {
            let text = format!("rchar: 9\nread_bytes: {read}\nwrite_bytes: {written}\n");
            put(&self.roots.proc.join(format!("{pid}/io")), &text);
        }

        /// A cgroup with this CPU time and these processes.
        fn group(&self, rel: &str, cpu_usec: u64, pids: &[u32]) -> PathBuf {
            let dir = self.roots.cgroup.join(rel);
            put(&dir.join("cpu.stat"), &format!("usage_usec {cpu_usec}\n"));
            let pids: String = pids.iter().map(|p| format!("{p}\n")).collect();
            put(&dir.join("cgroup.procs"), &pids);
            dir
        }

        fn term(&self, id: &str, cpu_usec: u64, pids: &[u32]) -> (String, PathBuf) {
            let unit = format!("{USER}/user@1000.service/app.slice/kb-term@{id}.service");
            (id.to_string(), self.group(&unit, cpu_usec, pids))
        }

        fn unit(&self, unit: &str, cpu_usec: u64, pids: &[u32], io_stat: &str) {
            let dir = self.group(&format!("system.slice/{unit}"), cpu_usec, pids);
            put(&dir.join("io.stat"), io_stat);
        }

        /// A disk, the partitions it has and what it is made of.
        fn disk(&self, name: &str, dev: &str, parts: &[&str], made_of: &[&str]) {
            let dir = self.roots.block.join(name);
            put(&dir.join("dev"), &format!("{dev}\n"));
            for part in parts {
                std::fs::create_dir_all(dir.join(part)).unwrap();
            }
            for below in made_of {
                std::fs::create_dir_all(dir.join("slaves").join(below)).unwrap();
            }
        }
    }

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// `new` as if it had been taken `secs` after `old`.
    fn after(old: &Reading, secs: u64, mut new: Reading) -> Reading {
        for (dir, group) in &mut new.groups {
            if let Some(before) = old.groups.get(dir) {
                group.counters.at = before.counters.at + Duration::from_secs(secs);
            }
        }
        new
    }

    fn psi(some_avg10: f64) -> Option<Psi> {
        Some(Psi {
            some_avg10,
            ..Psi::default()
        })
    }

    #[test]
    fn a_disk_below_an_array_counts_once() {
        let host = Host::new();
        host.disk("sda", "8:0", &["sda1", "sda2"], &[]);
        host.disk("sdb", "8:16", &["sdb1"], &[]);
        host.disk("sdc", "8:32", &[], &[]);
        host.disk("md0", "9:0", &[], &["sda1", "sdb1"]);
        host.disk("dm-0", "253:0", &[], &["md0"]);
        host.disk("loop0", "7:0", &[], &[]);
        let disks = Disks::read(&host.roots.block);
        let sum = |text: &str| {
            let d = disks.sum(text);
            (d.read, d.written)
        };
        let array = "9:0 rbytes=30 wbytes=100 rios=1 wios=1 dbytes=0 dios=0\n\
                     8:0 rbytes=10 wbytes=100 rios=1 wios=1 dbytes=0 dios=0\n\
                     8:16 rbytes=20 wbytes=100 rios=1 wios=1 dbytes=0 dios=0\n";
        assert_eq!(sum(array), (30, 100));
        // A disk that is in no array counts beside it.
        assert_eq!(sum(&format!("{array}8:32 rbytes=5 wbytes=6\n")), (35, 106));
        // Two levels down, also when the level between is not in the file.
        assert_eq!(
            sum("253:0 rbytes=30 wbytes=100\n8:0 rbytes=30 wbytes=100\n"),
            (30, 100)
        );
        // With no array in the file the disk itself is all there is.
        assert_eq!(sum("8:0 rbytes=7 wbytes=8\n"), (7, 8));
        // A file used as a disk counts where the file is.
        assert_eq!(
            sum("7:0 rbytes=9 wbytes=9\n8:0 rbytes=9 wbytes=9\n"),
            (9, 9)
        );
        // Devices without figures before the one with them, and other lines.
        assert_eq!(
            sum("7:1 7:2 8:32 rbytes=1 wbytes=2\n8:16\nnonsense\n"),
            (1, 2)
        );
        assert_eq!(sum(""), (0, 0));
    }

    #[test]
    fn a_process_that_ended_or_cannot_be_read_does_not_spoil_the_sum() {
        let host = Host::new();
        host.pid(11, 100, 10);
        host.pid(12, 200, 20);
        // 13 has ended; 14 is there and cannot be read.
        std::fs::create_dir_all(host.roots.proc.join("14/io")).unwrap();
        let (_, dir) = host.term("abcd1234", 0, &[11, 12, 13, 14]);
        let disk = |pids: &str| disk_of_pids(&host.roots.proc, &dir, pids.to_string());
        let want = Disk {
            read: 300,
            written: 30,
            hidden: 1,
        };
        assert_eq!(disk("11\n12\n13\n14\n"), Some(want));
        // Nothing readable is not known, which is not the same as zero.
        assert_eq!(disk("14\n"), None);
        assert_eq!(disk(""), None);
        // One that ended is looked for again in a fresh list.
        host.term("abcd1234", 0, &[11]);
        assert_eq!(disk("13\n12\n").map(|d| d.read), Some(100));
    }

    #[test]
    fn a_counter_that_fell_gives_no_rate() {
        let at = Instant::now();
        let counters = |secs: u64, cpu: u64, read: u64, written: u64, hidden: usize| Counters {
            at: at + Duration::from_secs(secs),
            cpu_usec: Some(cpu),
            disk: Some(Disk {
                read,
                written,
                hidden,
            }),
        };
        let old = counters(0, 1_000_000, 50 * MB, 10, 1);
        let rates = Rates::between(&old, &counters(5, 10_000_000, 100 * MB, 10, 1));
        assert_eq!(rates.cpu_cores, Some(1.8));
        assert_eq!((rates.read_bps, rates.write_bps), (Some(10 * MB), Some(0)));
        let fell = Rates::between(&old, &counters(5, 10_000_000, 40 * MB, 20, 1));
        assert_eq!(fell.cpu_cores, Some(1.8), "the other counter stands");
        assert_eq!((fell.read_bps, fell.write_bps), (None, None));
        let less_cpu = Rates::between(&old, &counters(5, 10, 100 * MB, 10, 1));
        assert_eq!(less_cpu.cpu_cores, None);
        // A process that was hidden is there now with all it ever read.
        let seen = Rates::between(&old, &counters(5, 10_000_000, 900 * MB, 10, 0));
        assert_eq!(seen.read_bps, None);
        // No time between them: no rate, and no division by zero.
        assert_eq!(Rates::between(&old, &old), Rates::default());
    }

    #[test]
    fn the_first_reading_has_no_rates_and_the_second_has() {
        let host = Host::new();
        host.pressure("io", 55.0);
        host.pressure("cpu", 12.0);
        host.pid(11, 100 * MB, 0);
        let terms = [host.term("abcd1234", 5_000_000, &[11])];
        put(
            &terms[0].1.join("io.pressure"),
            "some avg10=70.00 avg60=1.00\nfull avg10=61.50 avg60=1.00\n",
        );
        host.unit("docker-a.scope", 1_000_000, &[], "8:0 rbytes=0 wbytes=0\n");
        let first = read_all(&host.roots, &terms);
        let load = compare(&host.roots, None, (false, false), &first);
        assert_eq!(load.terms["abcd1234"].rates, Rates::default());
        assert_eq!(load.terms["abcd1234"].io_full_avg10, Some(61.5));
        assert!(load.others.is_empty());
        assert!(load.io_busy && !load.cpu_busy);
        assert_eq!(load.io.unwrap().some_avg10, 55.0);

        host.pid(11, 550 * MB, 20 * MB);
        host.term("abcd1234", 23_000_000, &[11]);
        host.unit(
            "docker-a.scope",
            1_000_000,
            &[],
            "8:0 rbytes=104857600 wbytes=0\n",
        );
        let second = after(&first, 10, read_all(&host.roots, &terms));
        let load = compare(&host.roots, Some(&first), (false, false), &second);
        let want = Rates {
            cpu_cores: Some(1.8),
            read_bps: Some(45 * MB),
            write_bps: Some(2 * MB),
        };
        assert_eq!(load.terms["abcd1234"].rates, want);
        assert_eq!(load.others.len(), 1);
        assert_eq!(load.others[0].kind, LoadKind::Container);
        assert_eq!(load.others[0].read_bps, Some(10 * MB));

        // A terminal that is new since then has no rates yet.
        host.pid(21, 900 * MB, 0);
        let newcomer = host.term("feed0002", 90_000_000, &[21]);
        let with_new = [terms[0].clone(), newcomer];
        let third = after(&second, 10, read_all(&host.roots, &with_new));
        let load = compare(&host.roots, Some(&second), (false, false), &third);
        assert_eq!(load.terms["feed0002"].rates, Rates::default());
    }

    #[test]
    fn busy_starts_above_the_limit_and_ends_below_half_of_it() {
        let mut was = false;
        let mut said = Vec::new();
        for some in [39.0, 40.0, 41.0, 39.0, 21.0, 20.0, 19.9, 39.0, 41.0] {
            was = is_busy(was, psi(some), IO_BUSY);
            said.push(was);
        }
        let want = [false, false, true, true, true, true, false, false, true];
        assert_eq!(said, want);
        assert!(!is_busy(true, None, IO_BUSY), "a host without the file");
        assert!(!is_busy(false, psi(50.0), CPU_BUSY));
        assert!(is_busy(false, psi(50.1), CPU_BUSY));
    }

    #[test]
    fn the_rest_is_named_and_the_own_programs_are_one() {
        let host = Host::new();
        let own = format!("{USER}/user@1000.service/app.slice");
        let all = |secs: u64| {
            let cpu = secs * 1_000_000;
            host.pid(1, secs * 2 * MB, 0);
            host.pid(2, secs * 3 * MB, 0);
            host.pid(3, secs * 90 * MB, 0);
            host.group(&format!("{own}/editor.service"), cpu, &[1]);
            // A cgroup inside one with processes: its CPU time is in that of
            // the outer one, its disk use is not.
            host.group(&format!("{USER}/session-1.scope"), cpu, &[2]);
            host.group(&format!("{USER}/session-1.scope/inner"), cpu, &[1]);
            let term = host.term("abcd1234", cpu, &[3]);
            let line = |mb: u64| format!("8:0 rbytes={} wbytes=0\n", secs * mb * MB);
            host.unit("docker-aa.scope", 0, &[31, 32], &line(50));
            host.unit("docker-bb.scope", 0, &[33], &line(40));
            host.unit("backup.service", 0, &[], &line(30));
            host.unit("system-ci.slice/ci@1.service", 4 * cpu, &[], "");
            host.unit("idle.service", 0, &[], &line(0));
            for i in 0..8 {
                host.unit(&format!("small{i}.service"), 0, &[], &line(1));
            }
            term
        };
        put(&host.roots.proc.join("31/comm"), "tini\n");
        put(&host.roots.proc.join("32/comm"), "post\u{1b}gres\u{202e}\n");
        put(&host.roots.proc.join("33/comm"), "bash\n");
        let terms = [all(0)];
        let first = read_all(&host.roots, &terms);
        all(10);
        let second = after(&first, 10, read_all(&host.roots, &terms));
        let load = compare(&host.roots, Some(&first), (false, false), &second);
        let rows: Vec<(LoadKind, &str)> = load
            .others
            .iter()
            .map(|o| (o.kind, o.name.as_str()))
            .collect();
        assert_eq!(rows.len(), MAX_OTHERS);
        // By the bigger of the two shares: 4 of the 6 cores come first.
        assert_eq!(rows[0], (LoadKind::Service, "ci@1"));
        assert!(rows.contains(&(LoadKind::Container, "postgres")));
        assert!(rows.contains(&(LoadKind::Container, "bash")));
        assert!(rows.contains(&(LoadKind::Service, "backup")));
        assert!(!rows.contains(&(LoadKind::Service, "idle")));
        let own: Vec<&OtherLoad> = load
            .others
            .iter()
            .filter(|o| o.kind == LoadKind::Own)
            .collect();
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].cpu_cores, Some(2.0));
        assert_eq!(own[0].read_bps, Some(7 * MB), "without the terminal's 90");
    }

    #[tokio::test]
    async fn two_requests_at_once_share_one_reading() {
        let host = Host::new();
        host.pressure("io", 90.0);
        host.pid(11, 100 * MB, 0);
        let terms = vec![host.term("abcd1234", 0, &[11])];
        let state = LoadState::default();
        let first = sample(&state, host.roots.clone(), terms.clone()).await;
        assert!(first.io_busy);
        assert_eq!(first.terms["abcd1234"].rates, Rates::default());
        host.pid(11, 900 * MB, 0);
        // Set forward: a slow test host must not make the reading old.
        let soon = Instant::now() + Duration::from_secs(3600);
        state.last.lock().await.as_mut().unwrap().taken = soon;
        let second = sample(&state, host.roots.clone(), terms).await;
        assert_eq!(second, first);
    }
}
