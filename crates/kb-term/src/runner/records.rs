//! The runner's per-terminal sidecar records (BPH-S1): `launch.json` and
//! `exit.json` inside `<run-dir>/s/<id>/`.
//!
//! They are runtime facts on tmpfs: they survive a runner or daemon restart
//! and are lost on reboot. They are never indexed and never leave the host
//! except as the typed `ended` fields of a listing.
//!
//! * `launch.json` (`kb-term-launch/1`) is written once, at launch: what the
//!   terminal was, so a dead terminal can still say so.
//! * `exit.json` (`kb-term-exit/1`) says why it ended. It has TWO writers:
//!   the runner's `pause` op and the per-instance `kb-term-ended@<id>`
//!   failure handler (`kb-term record-exit`). **The first writer wins**: the
//!   file is created with a hard link from a finished temp file, which is
//!   atomic (no reader ever sees a half-written record) and fails when the
//!   name exists. A record is never overwritten except by the pause op
//!   finalising its OWN `pausing` record.
//!
//! Neither file ever holds prompt or transcript text.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::runner::ids::valid_id;
use crate::wire::{EndReason, EndedBy, EndedInfo, ExitState};

/// File name of the launch record.
pub const LAUNCH_FILE: &str = "launch.json";
/// File name of the exit record.
pub const EXIT_FILE: &str = "exit.json";
/// Schema string of the launch record.
pub const LAUNCH_SCHEMA: &str = "kb-term-launch/1";
/// Schema string of the exit record.
pub const EXIT_SCHEMA: &str = "kb-term-exit/1";

/// `launch.json`: the facts of a launch, so a dead terminal keeps its
/// identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchRecord {
    /// Always [`LAUNCH_SCHEMA`].
    pub schema: String,
    /// The harness (closed set).
    pub harness: String,
    /// The working directory the terminal was launched in.
    pub cwd: String,
    /// Launch time, unix seconds.
    pub started_unix: i64,
    /// The harness session id this launch resumed, if any.
    #[serde(default)]
    pub resume_sid: Option<String>,
    /// `fullscreen` only; absent means classic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    /// The look the terminal has (`light`, `dark`), kept up to date on a
    /// change; absent for one that never got a look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<String>,
    /// The program was left on its own theme.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_theme: bool,
}

/// `exit.json`: why a terminal ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitRecord {
    /// Always [`EXIT_SCHEMA`].
    pub schema: String,
    /// The facts (flattened, so the file is one flat object).
    #[serde(flatten)]
    pub info: EndedInfo,
}

impl ExitRecord {
    /// A record around `info`.
    pub fn new(info: EndedInfo) -> Self {
        ExitRecord {
            schema: EXIT_SCHEMA.to_string(),
            info,
        }
    }
}

/// `<sessions_dir>/<id>`.
pub fn session_dir(sessions_dir: &Path, id: &str) -> PathBuf {
    sessions_dir.join(id)
}

/// Write `launch.json` atomically (temp file, rename), mode 0600. Best
/// effort for the caller: a launch never fails because a record could not be
/// written.
pub fn write_launch(dir: &Path, rec: &LaunchRecord) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(rec).map_err(std::io::Error::other)?;
    let tmp = dir.join(format!(".{LAUNCH_FILE}.{}.tmp", std::process::id()));
    write_private(&tmp, &bytes)?;
    std::fs::rename(&tmp, dir.join(LAUNCH_FILE))
}

/// Read `launch.json`; `None` when absent or unreadable.
pub fn read_launch(dir: &Path) -> Option<LaunchRecord> {
    let raw = std::fs::read(dir.join(LAUNCH_FILE)).ok()?;
    let rec: LaunchRecord = serde_json::from_slice(&raw).ok()?;
    (rec.schema == LAUNCH_SCHEMA).then_some(rec)
}

/// Read `exit.json`; `None` when absent, unreadable or of another schema.
pub fn read_exit(dir: &Path) -> Option<ExitRecord> {
    parse_exit(&std::fs::read(dir.join(EXIT_FILE)).ok()?)
}

/// The record in the bytes of an `exit.json`; `None` when they are not one.
pub fn parse_exit(raw: &[u8]) -> Option<ExitRecord> {
    let rec: ExitRecord = serde_json::from_slice(raw).ok()?;
    (rec.schema == EXIT_SCHEMA).then_some(rec)
}

/// Create `exit.json` only if no record exists: the first writer wins.
/// `Ok(true)` when this call created it, `Ok(false)` when a record was
/// already there (it is left untouched). The content is complete before the
/// name appears, so a concurrent reader never sees a partial record.
pub fn create_exit_exclusive(dir: &Path, rec: &ExitRecord) -> std::io::Result<bool> {
    let bytes = serde_json::to_vec(rec).map_err(std::io::Error::other)?;
    let tmp = dir.join(format!(".{EXIT_FILE}.{}.new", unique_suffix()));
    write_private(&tmp, &bytes)?;
    let linked = std::fs::hard_link(&tmp, dir.join(EXIT_FILE));
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Replace the pause op's OWN `pausing` record with its final form. A
/// record that is not a `pausing` pause record (another writer's, or already
/// final) is left alone and `Ok(false)` is returned.
pub fn finalise_pause(dir: &Path, rec: &ExitRecord) -> std::io::Result<bool> {
    match read_exit(dir) {
        Some(cur) if cur.info.state == ExitState::Pausing && cur.info.reason.is_pause() => {}
        _ => return Ok(false),
    }
    let bytes = serde_json::to_vec(rec).map_err(std::io::Error::other)?;
    let tmp = dir.join(format!(".{EXIT_FILE}.{}.fin", unique_suffix()));
    write_private(&tmp, &bytes)?;
    std::fs::rename(&tmp, dir.join(EXIT_FILE))?;
    Ok(true)
}

/// Remove `exit.json` only when it is a `pausing` pause record (the pause
/// op's own, taken back when the stop failed and the holder still lives).
pub fn remove_own_pausing(dir: &Path) {
    if let Some(cur) = read_exit(dir) {
        if cur.info.state == ExitState::Pausing && cur.info.reason.is_pause() {
            let _ = std::fs::remove_file(dir.join(EXIT_FILE));
        }
    }
}

/// What a pause that is not finished wrote; `None` for any other record.
pub fn read_pausing(dir: &Path) -> Option<EndedInfo> {
    let info = read_exit(dir)?.info;
    (info.state == ExitState::Pausing && info.reason.is_pause()).then_some(info)
}

/// The terminals with a [`read_pausing`] record.
pub fn pausing_ids(sessions_dir: &Path) -> Vec<String> {
    let dirs = std::fs::read_dir(sessions_dir)
        .into_iter()
        .flatten()
        .flatten();
    dirs.filter(|d| read_pausing(&d.path()).is_some())
        .filter_map(|d| d.file_name().into_string().ok())
        .filter(|id| valid_id(id))
        .collect()
}

fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}.{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let res = f.write_all(bytes).and_then(|()| f.flush());
    if res.is_err() {
        let _ = std::fs::remove_file(path);
    }
    res
}

/// The reason, author and result of a unit that ended by itself, from the
/// systemd service result a failure handler is given
/// (`$MONITOR_SERVICE_RESULT`) and the unit's own kill counters
/// (`OOMKills`, `ManagedOOMKills`; `None` = unknown).
///
/// `Result=oom-kill` is an OOM kill. Holders run with `OOMPolicy=continue`,
/// and then a kernel OOM kill ends as `Result=signal`, so for a `signal` or
/// `core-dump` result a non-zero counter is the evidence: `OOMKills` is the
/// kernel, `ManagedOOMKills` is systemd-oomd. The wire has no author that
/// tells the two apart (both are `Host`), so the distinction rides in the
/// result text (the third element), never in a new enum value. Nothing else
/// is ever inferred to be an OOM kill.
pub fn classify_service_result(
    result: &str,
    oom_kills: Option<u64>,
    managed_oom_kills: Option<u64>,
) -> (EndReason, EndedBy, Option<&'static str>) {
    match result {
        "oom-kill" => (EndReason::OomKill, EndedBy::Host, None),
        "signal" | "core-dump" => {
            if oom_kills.is_some_and(|n| n > 0) {
                let tag = if result == "signal" {
                    "signal+oom-kill"
                } else {
                    "core-dump+oom-kill"
                };
                (EndReason::OomKill, EndedBy::Host, Some(tag))
            } else if managed_oom_kills.is_some_and(|n| n > 0) {
                let tag = if result == "signal" {
                    "signal+systemd-oomd"
                } else {
                    "core-dump+systemd-oomd"
                };
                (EndReason::OomKill, EndedBy::Host, Some(tag))
            } else {
                (EndReason::Signal, EndedBy::Unknown, None)
            }
        }
        "success" => (EndReason::Exited, EndedBy::SelfExit, None),
        "" => (EndReason::Unknown, EndedBy::Unknown, None),
        _ => (EndReason::Failed, EndedBy::Unknown, None),
    }
}

/// Parse `systemctl show -p OOMKills -p ManagedOOMKills` output into the two
/// counters. `[not set]`, an empty or unparsable value and the all-ones
/// sentinel systemd prints once a unit is reset or has no accounting are
/// `None` (unknown), never zero.
pub fn parse_systemctl_oom_kills(text: &str) -> (Option<u64>, Option<u64>) {
    let (mut kernel, mut managed) = (None, None);
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let n = v.trim().parse::<u64>().ok().filter(|n| *n != u64::MAX);
        match k.trim() {
            "OOMKills" => kernel = n,
            "ManagedOOMKills" => managed = n,
            _ => {}
        }
    }
    (kernel, managed)
}

/// The environment a failure handler reads (systemd sets these for a unit
/// triggered by `OnFailure=`; man systemd.exec, "Environment variables
/// in spawned processes").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MonitorEnv {
    /// `$MONITOR_SERVICE_RESULT`.
    pub service_result: Option<String>,
    /// `$MONITOR_EXIT_CODE`: `exited`, `killed` or `dumped`.
    pub exit_code: Option<String>,
    /// `$MONITOR_EXIT_STATUS`: the status number, or the signal name.
    pub exit_status: Option<String>,
    /// The failed unit's `OOMKills` (kernel), when it could be read.
    pub oom_kills: Option<u64>,
    /// The failed unit's `ManagedOOMKills` (systemd-oomd), when read.
    pub managed_oom_kills: Option<u64>,
}

/// Build the record the failure handler writes. Pure: the memory facts come
/// from the caller, the clock too.
pub fn record_from_monitor(
    env: &MonitorEnv,
    memory: Option<crate::wire::EndMemory>,
    now_unix: i64,
) -> ExitRecord {
    let result = env.service_result.clone().filter(|r| !r.is_empty());
    let (reason, by, tagged) = classify_service_result(
        result.as_deref().unwrap_or(""),
        env.oom_kills,
        env.managed_oom_kills,
    );
    let mut info = EndedInfo::new(ExitState::Done, reason, by);
    info.at_unix = Some(now_unix);
    info.result = tagged
        .map(str::to_string)
        .or_else(|| result.map(|r| r.chars().take(32).collect()));
    let status = env.exit_status.as_deref().map(str::trim).unwrap_or("");
    match env.exit_code.as_deref() {
        Some("exited") => info.exit_status = status.parse().ok(),
        Some("killed") | Some("dumped") if !status.is_empty() => {
            info.signal = Some(status.chars().take(32).collect());
        }
        _ => {}
    }
    info.memory = memory.filter(|m| *m != crate::wire::EndMemory::default());
    ExitRecord::new(info)
}

/// What `kb-term record-exit` did, for the handler's one log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordOutcome {
    /// A new record was written.
    Written,
    /// A record already existed (the pause op, or an earlier handler run).
    AlreadyRecorded,
    /// The id has no session directory: not a terminal this runner launched.
    NoSession,
}

/// Parse `systemctl show -p MemoryPeak -p MemoryCurrent -p MemorySwapCurrent`
/// output into the memory block of an exit record. `[not set]`, an empty
/// value, `infinity` and the all-ones sentinel systemd prints for "no
/// accounting" are ignored. Best effort: the unit may already be gone.
pub fn parse_systemctl_memory(text: &str) -> Option<crate::wire::EndMemory> {
    let mut mem = crate::wire::EndMemory::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let Ok(n) = v.trim().parse::<u64>() else {
            continue;
        };
        if n == u64::MAX {
            continue;
        }
        match k.trim() {
            "MemoryPeak" => mem.peak_bytes = Some(n),
            "MemoryCurrent" => mem.current_bytes = Some(n),
            "MemorySwapCurrent" => mem.swap_bytes = Some(n),
            _ => {}
        }
    }
    (mem != crate::wire::EndMemory::default()).then_some(mem)
}

/// Write the exit record for a unit that failed on its own. Writes only when
/// the session directory exists, and never over an existing record: a pause
/// that got there first, or an earlier run of the handler, wins.
pub fn record_exit(
    sessions_dir: &Path,
    id: &str,
    env: &MonitorEnv,
    memory: Option<crate::wire::EndMemory>,
    now_unix: i64,
) -> std::io::Result<RecordOutcome> {
    if !crate::runner::ids::valid_id(id) {
        return Ok(RecordOutcome::NoSession);
    }
    let dir = session_dir(sessions_dir, id);
    if !dir.is_dir() {
        return Ok(RecordOutcome::NoSession);
    }
    let rec = record_from_monitor(env, memory, now_unix);
    if create_exit_exclusive(&dir, &rec)? {
        Ok(RecordOutcome::Written)
    } else {
        Ok(RecordOutcome::AlreadyRecorded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::EndMemory;

    fn rec(reason: EndReason, state: ExitState) -> ExitRecord {
        let mut info = EndedInfo::new(state, reason, EndedBy::Policy);
        info.at_unix = Some(1_700_000_000);
        ExitRecord::new(info)
    }

    #[test]
    fn launch_record_round_trips_and_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let l = LaunchRecord {
            schema: LAUNCH_SCHEMA.to_string(),
            harness: "claude".to_string(),
            cwd: "/work/proj".to_string(),
            started_unix: 1_700_000_000,
            resume_sid: Some("sid-1".to_string()),
            renderer: Some("fullscreen".to_string()),
            look: Some("light".to_string()),
            own_theme: true,
        };
        write_launch(dir.path(), &l).unwrap();
        assert_eq!(read_launch(dir.path()), Some(l));
        let mode = std::fs::metadata(dir.path().join(LAUNCH_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        // No temp file is left behind.
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![LAUNCH_FILE.to_string()]);
    }

    #[test]
    fn a_launch_record_of_another_schema_or_garbage_reads_as_absent() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(LAUNCH_FILE), b"{\"schema\":\"x/9\"}").unwrap();
        assert_eq!(read_launch(dir.path()), None);
        std::fs::write(dir.path().join(LAUNCH_FILE), b"not json").unwrap();
        assert_eq!(read_launch(dir.path()), None);
        assert_eq!(read_exit(dir.path()), None);
    }

    /// The first writer wins: a record that is already there is never
    /// replaced by a later creator, whichever it is.
    #[test]
    fn the_first_exit_record_wins_and_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let oom = rec(EndReason::OomKill, ExitState::Done);
        assert!(create_exit_exclusive(dir.path(), &oom).unwrap());
        let pause = rec(EndReason::PausedMemory, ExitState::Pausing);
        assert!(
            !create_exit_exclusive(dir.path(), &pause).unwrap(),
            "the second creator loses"
        );
        assert_eq!(read_exit(dir.path()), Some(oom.clone()));
        // The pause op's finaliser refuses a record that is not its own.
        let fin = rec(EndReason::PausedMemory, ExitState::Done);
        assert!(!finalise_pause(dir.path(), &fin).unwrap());
        assert_eq!(read_exit(dir.path()), Some(oom));
        // Nor does taking back "its own" pausing record touch it.
        remove_own_pausing(dir.path());
        assert!(read_exit(dir.path()).is_some());
    }

    #[test]
    fn a_pause_record_is_finalised_in_place_and_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let pausing = rec(EndReason::PausedManual, ExitState::Pausing);
        assert!(create_exit_exclusive(dir.path(), &pausing).unwrap());
        let mut done = rec(EndReason::PausedManual, ExitState::Done);
        done.info.forced = Some(false);
        assert!(finalise_pause(dir.path(), &done).unwrap());
        assert_eq!(read_exit(dir.path()), Some(done));
        // Final now: a second finalise is a no-op.
        assert!(!finalise_pause(dir.path(), &pausing).unwrap());
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![EXIT_FILE.to_string()], "{names:?}");
    }

    #[test]
    fn taking_back_an_own_pausing_record_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let pausing = rec(EndReason::PausedMemory, ExitState::Pausing);
        assert!(create_exit_exclusive(dir.path(), &pausing).unwrap());
        remove_own_pausing(dir.path());
        assert_eq!(read_exit(dir.path()), None);
    }

    /// Two creators racing for the name: exactly one wins, and what is on
    /// disk is one complete record.
    #[test]
    fn racing_creators_produce_exactly_one_winner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let reason = if i % 2 == 0 {
                        EndReason::OomKill
                    } else {
                        EndReason::PausedMemory
                    };
                    let state = if i % 2 == 0 {
                        ExitState::Done
                    } else {
                        ExitState::Pausing
                    };
                    create_exit_exclusive(&path, &rec(reason, state)).unwrap()
                })
            })
            .collect();
        let wins = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|w| *w)
            .count();
        assert_eq!(wins, 1);
        assert!(read_exit(&path).is_some(), "one complete record on disk");
    }

    #[test]
    fn the_exit_record_is_one_flat_object_and_unknown_values_read_as_unknown() {
        let r = rec(EndReason::OomKill, ExitState::Done);
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(
            json,
            r#"{"schema":"kb-term-exit/1","state":"done","reason":"oom_kill","by":"policy","at_unix":1700000000}"#
        );
        let newer = r#"{"schema":"kb-term-exit/1","state":"later","reason":"cosmic_ray","by":"aliens","at_unix":5,"new_field":1}"#;
        let parsed: ExitRecord = serde_json::from_str(newer).unwrap();
        assert_eq!(parsed.info.state, ExitState::Unknown);
        assert_eq!(parsed.info.reason, EndReason::Unknown);
        assert_eq!(parsed.info.by, EndedBy::Unknown);
        assert_eq!(parsed.info.at_unix, Some(5));
    }

    #[test]
    fn only_the_oom_kill_result_is_recorded_as_an_oom_kill() {
        assert_eq!(
            classify_service_result("oom-kill", None, None),
            (EndReason::OomKill, EndedBy::Host, None)
        );
        assert_eq!(
            classify_service_result("signal", None, None).0,
            EndReason::Signal
        );
        assert_eq!(
            classify_service_result("core-dump", None, None).0,
            EndReason::Signal
        );
        for failed in ["exit-code", "timeout", "resources", "protocol", "watchdog"] {
            assert_eq!(
                classify_service_result(failed, None, None).0,
                EndReason::Failed,
                "{failed}"
            );
        }
        assert_eq!(
            classify_service_result("", None, None).0,
            EndReason::Unknown
        );
        assert_eq!(
            classify_service_result("success", None, None).0,
            EndReason::Exited
        );
    }

    #[test]
    fn a_failure_handler_record_carries_the_monitor_facts() {
        let mem = EndMemory {
            peak_bytes: Some(6_100_000_000),
            ..EndMemory::default()
        };
        let r = record_from_monitor(
            &MonitorEnv {
                service_result: Some("oom-kill".to_string()),
                exit_code: Some("killed".to_string()),
                exit_status: Some("KILL".to_string()),
                ..MonitorEnv::default()
            },
            Some(mem.clone()),
            1_700_000_100,
        );
        assert_eq!(r.info.reason, EndReason::OomKill);
        assert_eq!(r.info.by, EndedBy::Host);
        assert_eq!(r.info.state, ExitState::Done);
        assert_eq!(r.info.signal.as_deref(), Some("KILL"));
        assert_eq!(r.info.exit_status, None);
        assert_eq!(r.info.result.as_deref(), Some("oom-kill"));
        assert_eq!(r.info.memory, Some(mem));
        assert_eq!(r.info.at_unix, Some(1_700_000_100));

        let r = record_from_monitor(
            &MonitorEnv {
                service_result: Some("exit-code".to_string()),
                exit_code: Some("exited".to_string()),
                exit_status: Some("3".to_string()),
                ..MonitorEnv::default()
            },
            Some(EndMemory::default()),
            7,
        );
        assert_eq!(r.info.reason, EndReason::Failed);
        assert_eq!(r.info.exit_status, Some(3));
        assert_eq!(r.info.memory, None, "an empty memory block is omitted");

        // No environment at all (a handler started by hand): unknown, never
        // an invented cause.
        let r = record_from_monitor(&MonitorEnv::default(), None, 7);
        assert_eq!(r.info.reason, EndReason::Unknown);
        assert_eq!(r.info.by, EndedBy::Unknown);
    }

    #[test]
    fn systemctl_memory_ignores_unset_and_sentinels() {
        let m = parse_systemctl_memory(
            "MemoryPeak=123\nMemoryCurrent=[not set]\nMemorySwapCurrent=18446744073709551615\n",
        )
        .unwrap();
        assert_eq!(m.peak_bytes, Some(123));
        assert_eq!(m.current_bytes, None);
        assert_eq!(m.swap_bytes, None);
        assert!(parse_systemctl_memory("MemoryPeak=[not set]\n").is_none());
        assert!(parse_systemctl_memory("").is_none());
    }

    #[test]
    fn record_exit_writes_once_and_only_for_a_known_session() {
        let root = tempfile::tempdir().unwrap();
        let env = MonitorEnv {
            service_result: Some("oom-kill".to_string()),
            exit_code: Some("killed".to_string()),
            exit_status: Some("KILL".to_string()),
            ..MonitorEnv::default()
        };
        let id = "aaaa1111";
        assert_eq!(
            record_exit(root.path(), id, &env, None, 5).unwrap(),
            RecordOutcome::NoSession
        );
        assert!(!root.path().join(id).exists());
        assert_eq!(
            record_exit(root.path(), "../x", &env, None, 5).unwrap(),
            RecordOutcome::NoSession
        );
        std::fs::create_dir_all(root.path().join(id)).unwrap();
        assert_eq!(
            record_exit(root.path(), id, &env, None, 5).unwrap(),
            RecordOutcome::Written
        );
        let rec = read_exit(&root.path().join(id)).unwrap();
        assert_eq!(rec.info.reason, EndReason::OomKill);
        assert_eq!(rec.info.signal.as_deref(), Some("KILL"));
        // A second run (or a pause that already recorded) never overwrites.
        let other = MonitorEnv::default();
        assert_eq!(
            record_exit(root.path(), id, &other, None, 9).unwrap(),
            RecordOutcome::AlreadyRecorded
        );
        assert_eq!(
            read_exit(&root.path().join(id)).unwrap().info.reason,
            EndReason::OomKill
        );
    }

    #[test]
    fn a_kernel_oom_kill_under_oompolicy_continue_is_still_an_oom_kill() {
        // Verified on the host: OOMPolicy=continue ends as Result=signal
        // with OOMKills=1.
        let env = |k, m| MonitorEnv {
            service_result: Some("signal".to_string()),
            exit_code: Some("killed".to_string()),
            exit_status: Some("KILL".to_string()),
            oom_kills: k,
            managed_oom_kills: m,
        };
        let r = record_from_monitor(&env(Some(1), Some(0)), None, 1);
        assert_eq!(r.info.reason, EndReason::OomKill);
        assert_eq!(r.info.by, EndedBy::Host);
        assert_eq!(r.info.result.as_deref(), Some("signal+oom-kill"));
        assert_eq!(r.info.signal.as_deref(), Some("KILL"));

        let r = record_from_monitor(&env(Some(0), Some(2)), None, 1);
        assert_eq!(r.info.reason, EndReason::OomKill);
        assert_eq!(r.info.by, EndedBy::Host);
        assert_eq!(r.info.result.as_deref(), Some("signal+systemd-oomd"));

        // Unknown or zero counts never invent a cause.
        for (k, m) in [(None, None), (Some(0), Some(0)), (Some(0), None)] {
            let r = record_from_monitor(&env(k, m), None, 1);
            assert_eq!(r.info.reason, EndReason::Signal, "{k:?} {m:?}");
            assert_eq!(r.info.result.as_deref(), Some("signal"));
        }
        // Result=oom-kill alone keeps its meaning and its text.
        let r = record_from_monitor(
            &MonitorEnv {
                service_result: Some("oom-kill".to_string()),
                ..MonitorEnv::default()
            },
            None,
            1,
        );
        assert_eq!(r.info.reason, EndReason::OomKill);
        assert_eq!(r.info.result.as_deref(), Some("oom-kill"));
        // A plain failure with a stale counter is not an OOM kill.
        assert_eq!(
            classify_service_result("exit-code", Some(1), None).0,
            EndReason::Failed
        );
    }

    #[test]
    fn oom_kill_counts_parse_and_unknown_is_none() {
        assert_eq!(
            parse_systemctl_oom_kills("OOMKills=1\nManagedOOMKills=0\n"),
            (Some(1), Some(0))
        );
        assert_eq!(
            parse_systemctl_oom_kills("OOMKills=18446744073709551615\nManagedOOMKills=[not set]\n"),
            (None, None)
        );
        assert_eq!(parse_systemctl_oom_kills(""), (None, None));
    }
}
