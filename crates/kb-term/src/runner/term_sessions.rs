//! The `term_sessions` op (DISPREBIND): which harness session a terminal
//! hosts, as the RUNNER can attest it.
//!
//! After a daemon restart the daemon's live registry and its terminal <->
//! session binding are empty, and an idle session never beats, so nothing
//! tells the daemon which terminal an idle child lives in. The runner can:
//! it is on the same host, as the same user, as the harness, and Claude Code
//! writes a per-process record, `<claude dir>/sessions/<pid>.json`, holding
//! its own `pid`, `sessionId`, `cwd`, `procStart` and `kind`.
//!
//! A terminal is attested ONLY when every check holds:
//!
//! 1. the terminal's harness is `claude` (every other harness answers
//!    `null`; that is a stated limit, not an error);
//! 2. `<pane_pid>.json` is a regular file (never a symlink), small, parses,
//!    and its `pid` equals the pane pid, its `kind` is `interactive` and its
//!    `sessionId` is a plain token (the same grammar as `fs_tail`, so an id
//!    can never name a path);
//! 3. `/proc/<pane_pid>` is alive and its start time (field 22 of `stat`)
//!    equals the file's `procStart`, which guards a reused pid and a stale
//!    file left by a crashed process;
//! 4. the file's `cwd` equals the terminal's `@kb_cwd`.
//!
//! omp (OMPATTEST) is attested from the record it leaves per terminal device,
//! `<agent dir>/terminal-sessions/pts-<N>`: the working directory, then the
//! path of the session file. The record is rewritten when the user switches
//! session in that terminal, but a file can outlive its process and a device
//! number is reused, so a terminal is attested ONLY when every check holds:
//!
//! 1. the harness is `omp`, the pane is alive and has a pid and a cwd;
//! 2. the controlling terminal of `/proc/<pane_pid>/stat` (field 7) is a pts
//!    and names the record (`pts-<N>`; the name comes from nowhere else);
//! 3. the record is a regular file (never a symlink), small, its first line is
//!    the terminal's `@kb_cwd` and its second line is a path beneath
//!    `<agent dir>/sessions/` (no `..`) of a regular file named
//!    `<stamp>_<session id>.jsonl` with a plain id;
//! 4. the record is not older than the process (its mtime is at or after the
//!    process start, two seconds of slack), which rejects a record an earlier
//!    process left on the same device number. The one exception is a resume
//!    (next paragraph).
//!
//! **An older record after a resume.** omp does not write a record that already
//! says what it would write. After a restart of the machine a terminal is opened
//! again on the same device number, folder and session, so the record keeps the
//! time of the program before, until the session changes. Such a record attests
//! the session when this runner started the pane to resume exactly the session
//! it names (`@kb_resume_sid`), and omp names its record after this device (its
//! standard input is that pts). That is as strong as a newer record: the program
//! opened that session because its command line said so, and every other session
//! it could have gone to since would have changed the record and its time. Each
//! half alone is refused: the record alone may be an earlier program's, and the
//! launch alone does not know of a later `/resume` or `/new`. For the same
//! reason the daemon's ledger of resumed terminals, even with a pane process
//! that still lives, is not enough.
//!
//! Limit: a session switched by a means that does not rewrite the record is
//! attested as the one written there; the session's next beat corrects it.
//!
//! Anything else is `session_id: null`, never an error: an old file layout,
//! a missing file or a different harness just means "cannot attest".
//! READ-ONLY; nothing is cached or written. The readers of the two records are
//! shared with `session_holders`, which has no terminal to compare with.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::runner::discovery::SessionEntry;
use crate::runner::tail::valid_session_id;
use crate::wire::{Harness, HolderStand, HolderStatus, HolderWait, TermSessionEntry};

/// The per-process record is a few hundred bytes; anything larger is not one.
const RECORD_MAX_BYTES: u64 = 64 * 1024;
/// How much older than its process an omp record may look (rounding of the
/// process start to whole seconds and of the file time).
const START_SLACK: Duration = Duration::from_secs(2);
/// Linux gives pseudo-terminal slaves the majors 136 to 143.
const PTS_MAJORS: std::ops::RangeInclusive<u64> = 136..=143;

/// The host's Claude `sessions` folder: `$CLAUDE_CONFIG_DIR/sessions`, else
/// `$HOME/.claude/sessions` (the same base as the transcript `projects`
/// folder `fs_tail` reads).
pub fn sessions_dir() -> Option<PathBuf> {
    let base = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => PathBuf::from(std::env::var_os("HOME").filter(|v| !v.is_empty())?).join(".claude"),
    };
    Some(base.join("sessions"))
}

/// Field 22 (`starttime`, clock ticks since boot) of a `/proc/<pid>/stat`
/// line. The command name is parenthesised and may hold spaces and
/// parentheses, so the fields are counted after the LAST `)`.
pub(super) fn start_ticks(stat: &str) -> Option<&str> {
    let rest = &stat[stat.rfind(')')? + 1..];
    // After the `)` the first field is field 3 (the state), so field 22 is
    // the 20th (index 19).
    rest.split_whitespace().nth(19)
}

/// Attest every entry for Claude only (no omp agent folder). `sessions` is
/// the Claude `sessions` folder (`None` attests nothing), `proc_root` is
/// `/proc` (injected for tests).
pub fn attest_all(
    entries: &[SessionEntry],
    sessions: Option<&Path>,
    proc_root: &Path,
) -> Vec<TermSessionEntry> {
    attest_all_with(entries, sessions, None, proc_root)
}

/// Attest every entry, Claude and omp (OMPATTEST). `omp_agent` is omp's agent
/// folder (`None` attests no omp terminal).
pub fn attest_all_with(
    entries: &[SessionEntry],
    sessions: Option<&Path>,
    omp_agent: Option<&Path>,
    proc_root: &Path,
) -> Vec<TermSessionEntry> {
    entries
        .iter()
        .map(|e| TermSessionEntry {
            id: e.id.clone(),
            pane_pid: e.pane_pid,
            harness: e.harness.as_deref().and_then(Harness::parse),
            cwd: e.cwd.clone(),
            session_id: match e.harness.as_deref() {
                Some("claude") => sessions.and_then(|dir| attest_one(e, dir, proc_root)),
                Some("omp") => omp_agent.and_then(|dir| attest_omp(e, dir, proc_root)),
                _ => None,
            },
        })
        .collect()
}

/// Field 7 (`tty_nr`) of a `/proc/<pid>/stat` line, counted after the last
/// `)` like [`start_ticks`] (field 3 is the first one there, so field 7 is the
/// fifth).
pub(super) fn tty_nr(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(4)?.parse().ok()
}

/// The pts number of a `tty_nr`, `None` for no terminal (0) or a device that
/// is not a pseudo-terminal slave. The kernel packs a device as
/// `(minor & 0xff) | (major << 8) | ((minor & !0xff) << 12)`.
pub(super) fn pts_number(tty_nr: u64) -> Option<u64> {
    let major = (tty_nr >> 8) & 0xfff;
    let minor = (tty_nr & 0xff) | ((tty_nr >> 12) & 0xfff00);
    PTS_MAJORS.contains(&major).then_some(minor)
}

/// Clock ticks per second as `/proc` counts them.
pub(super) fn clock_ticks_per_sec() -> u64 {
    // SAFETY: sysconf takes an integer name and touches no memory of ours.
    let n = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u64::try_from(n).ok().filter(|n| *n > 0).unwrap_or(100)
}

/// When the process of a `stat` line started: the boot time of
/// `<proc_root>/stat` (`btime`) plus field 22 over the tick rate.
pub(super) fn process_start(stat: &str, proc_root: &Path) -> Option<SystemTime> {
    let ticks: u64 = start_ticks(stat)?.parse().ok()?;
    let machine = std::fs::read_to_string(proc_root.join("stat")).ok()?;
    let btime: u64 = machine
        .lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(btime + ticks / clock_ticks_per_sec()))
}

/// Whether a file last written at `written` was left by a program before the
/// one that started at `started`. Unknown times say no.
pub(super) fn older_than(written: Option<SystemTime>, started: Option<SystemTime>) -> bool {
    match (written, started) {
        (Some(written), Some(started)) => written + START_SLACK < started,
        _ => false,
    }
}

/// The record omp keeps for one terminal device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OmpRecord {
    /// It was written before the program at the terminal started.
    pub older: bool,
    /// The folder and the session file it names; `None` when the record cannot
    /// be read (a symlink, too large, another format).
    pub names: Option<(String, PathBuf)>,
}

/// Read `<agent>/terminal-sessions/pts-<pts>`. `None` when there is none.
pub(super) fn read_omp_record(
    agent: &Path,
    pts: u64,
    started: Option<SystemTime>,
) -> Option<OmpRecord> {
    let path = agent.join("terminal-sessions").join(format!("pts-{pts}"));
    let unread = |older| Some(OmpRecord { older, names: None });
    // A small regular file, never a symlink.
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return None,
        Err(_) => return unread(false),
    };
    let older = older_than(meta.modified().ok(), started);
    if !meta.file_type().is_file() || meta.len() > RECORD_MAX_BYTES {
        return unread(older);
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return unread(older);
    };
    let mut lines = text.lines();
    let names = match (lines.next(), lines.next()) {
        (Some(cwd), Some(file)) if !file.is_empty() => Some((cwd.to_string(), PathBuf::from(file))),
        _ => None,
    };
    Some(OmpRecord { older, names })
}

/// The session id in the name of an omp session file,
/// `<file-safe timestamp>_<session id>.jsonl` (the stamp holds no underscore).
pub(super) fn omp_file_session(file: &Path) -> Option<&str> {
    let stem = file.file_name()?.to_str()?.strip_suffix(".jsonl")?;
    let (_, sid) = stem.split_once('_')?;
    valid_session_id(sid).then_some(sid)
}

/// Whether omp names its record after the pseudo-terminal `pts`: it takes the
/// device at its standard input, and only without one the window of tmux, zellij
/// and others.
pub(super) fn omp_records_by(proc_root: &Path, pid: u32, pts: u64) -> bool {
    let input = proc_root.join(pid.to_string()).join("fd/0");
    std::fs::read_link(input).is_ok_and(|to| to == Path::new(&format!("/dev/pts/{pts}")))
}

/// OMPATTEST: the session an omp terminal hosts, from the record omp keeps
/// for the terminal device (module doc). Every check or `None`.
fn attest_omp(entry: &SessionEntry, agent: &Path, proc_root: &Path) -> Option<String> {
    if entry.harness.as_deref() != Some("omp") || entry.stale || entry.pane_dead {
        return None;
    }
    let pane_pid = entry.pane_pid.filter(|p| *p > 0)?;
    let cwd = entry.cwd.as_deref().filter(|c| !c.is_empty())?;
    // 2. The controlling terminal names the record.
    let stat = std::fs::read_to_string(proc_root.join(pane_pid.to_string()).join("stat")).ok()?;
    let pts = pts_number(tty_nr(&stat)?)?;
    // 3. Readable, and about this terminal's folder.
    let started = process_start(&stat, proc_root)?;
    let record = read_omp_record(agent, pts, Some(started))?;
    let (folder, file) = record.names?;
    if folder != cwd {
        return None;
    }
    let rel = file.strip_prefix(agent.join("sessions")).ok()?;
    if rel.as_os_str().is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    let sid = omp_file_session(&file)?;
    // 4. Not older than the process that would own it, unless that process was
    // started to resume this very session: omp leaves an equal record alone.
    let resumed =
        || entry.resume_sid.as_deref() == Some(sid) && omp_records_by(proc_root, pane_pid, pts);
    if record.older && !resumed() {
        return None;
    }
    let session_file = std::fs::symlink_metadata(&file).ok()?;
    session_file.file_type().is_file().then(|| sid.to_string())
}

/// What Claude Code's own record of one process says, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClaudeRecord {
    pub session_id: String,
    pub cwd: Option<String>,
    pub kind: Option<String>,
    /// The start time (clock ticks) of the process that wrote it.
    pub start: String,
    /// What it does now, in the harness's own word.
    pub status: Option<String>,
    /// Since when, as written.
    pub status_since: Option<String>,
    /// How it says it stands.
    pub stand: Option<HolderStand>,
}

/// One look at `<sessions>/<pid>.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ClaudeLook {
    /// There is no record for this pid.
    Absent,
    /// There is one, and it cannot be read (a symlink, too large, another
    /// format). `session_id` is what it still names, if anything.
    Unreadable {
        session_id: Option<String>,
        written: Option<SystemTime>,
    },
    Read(ClaudeRecord),
}

/// How often a record that does not parse is read again: the harness writes it
/// while it works, and a look can meet a half written one.
const RECORD_READS: u32 = 3;
const RECORD_READ_GAP: Duration = Duration::from_millis(10);

/// Read the harness's own record for exactly this pid. Whether that process
/// still is the one that wrote it is the caller's to check (`start`).
pub(super) fn read_claude_record(sessions: &Path, pid: u32) -> ClaudeLook {
    let path = sessions.join(format!("{pid}.json"));
    let mut look = ClaudeLook::Absent;
    for read in 0..RECORD_READS {
        if read > 0 {
            std::thread::sleep(RECORD_READ_GAP);
        }
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => return ClaudeLook::Absent,
            Err(_) => {
                return ClaudeLook::Unreadable {
                    session_id: None,
                    written: None,
                }
            }
        };
        let written = meta.modified().ok();
        if !meta.file_type().is_file() || meta.len() > RECORD_MAX_BYTES {
            return ClaudeLook::Unreadable {
                session_id: None,
                written,
            };
        }
        let parsed = match std::fs::read(&path) {
            Ok(bytes) => parse_claude_record(&bytes, pid),
            Err(e) if e.kind() == ErrorKind::NotFound => return ClaudeLook::Absent,
            Err(_) => Err(None),
        };
        look = match parsed {
            Ok(record) => return ClaudeLook::Read(record),
            Err(session_id) => ClaudeLook::Unreadable {
                session_id,
                written,
            },
        };
    }
    look
}

/// `Err` holds the session id a record in another format still names.
fn parse_claude_record(bytes: &[u8], pid: u32) -> Result<ClaudeRecord, Option<String>> {
    let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| None::<String>)?;
    if v.get("pid").and_then(serde_json::Value::as_u64) != Some(u64::from(pid)) {
        return Err(None);
    }
    let text = |key: &str| {
        v.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    let session_id = text("sessionId")
        .filter(|sid| valid_session_id(sid))
        .ok_or(None::<String>)?;
    let start = match v.get("procStart") {
        Some(serde_json::Value::String(s)) => s.trim().to_string(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    if start.is_empty() {
        return Err(Some(session_id));
    }
    Ok(ClaudeRecord {
        session_id,
        cwd: text("cwd"),
        kind: text("kind"),
        start,
        status: text("status"),
        status_since: v.get("statusUpdatedAt").map(ToString::to_string),
        stand: parse_stand(&v),
    })
}

/// `status`, `waitingFor` and `statusUpdatedAt` of a record: the words
/// `claude agents --json` documents, made into closed ones. A record of a Claude
/// without them has no stand.
fn parse_stand(v: &serde_json::Value) -> Option<HolderStand> {
    let word = |key: &str| v.get(key).and_then(serde_json::Value::as_str);
    let since_ms = v
        .get("statusUpdatedAt")
        .and_then(serde_json::Value::as_i64)
        .filter(|ms| *ms > 0)?;
    let status = match word("status")? {
        "busy" => HolderStatus::Busy,
        "idle" => HolderStatus::Idle,
        "shell" => HolderStatus::Shell,
        "waiting" => HolderStatus::Waiting,
        _ => HolderStatus::Other,
    };
    let waits_for = (status == HolderStatus::Waiting).then(|| match word("waitingFor") {
        Some("permission prompt" | "sandbox request" | "worker request") => HolderWait::Permission,
        Some("input needed") => HolderWait::Question,
        Some("dialog open") => HolderWait::Dialog,
        _ => HolderWait::Other,
    });
    Some(HolderStand {
        status,
        waits_for,
        since_ms,
    })
}

fn attest_one(entry: &SessionEntry, sessions: &Path, proc_root: &Path) -> Option<String> {
    // 1. Claude only; a dead or unanswering terminal attests nothing.
    if entry.harness.as_deref() != Some("claude") || entry.stale || entry.pane_dead {
        return None;
    }
    let pane_pid = entry.pane_pid.filter(|p| *p > 0)?;
    let cwd = entry.cwd.as_deref().filter(|c| !c.is_empty())?;
    // 2. The harness's own record for exactly this pid.
    let ClaudeLook::Read(record) = read_claude_record(sessions, pane_pid) else {
        return None;
    };
    if record.kind.as_deref() != Some("interactive") {
        return None;
    }
    // 4. The record's cwd is the terminal's launch cwd.
    if record.cwd.as_deref() != Some(cwd) {
        return None;
    }
    // 3. The process is alive and is the one that wrote the record.
    let stat = std::fs::read_to_string(proc_root.join(pane_pid.to_string()).join("stat")).ok()?;
    if start_ticks(&stat) != Some(record.start.as_str()) {
        return None;
    }
    Some(record.session_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PID: u32 = 4242;
    const SID: &str = "fe8f6cff-6c7b-40db-a595-2937e156ed22";
    const CWD: &str = "/work/proj";

    struct Host {
        _tmp: tempfile::TempDir,
        sessions: PathBuf,
        proc: PathBuf,
    }

    fn entry(harness: &str, pane_pid: Option<u32>, cwd: Option<&str>) -> SessionEntry {
        SessionEntry {
            id: "abcd1234".to_string(),
            harness: Some(harness.to_string()),
            cwd: cwd.map(str::to_string),
            started_unix: Some(1),
            resume_sid: None,
            pane_pid,
            pane_dead: false,
            exit_code: None,
            cols: Some(120),
            rows: Some(40),
            bracket_paste_flag: true,
            grid_owner: None,
            conf_version: 2,
            anchor_pid: None,
            stale: false,
            renderer: None,
            look: None,
            look_follows: false,
            unresponsive: false,
            ended: None,
            memory: None,
            meta: None,
        }
    }

    fn stat_line(pid: u32, comm: &str, start: &str) -> String {
        // Fields 3..=21 are filler, field 22 is the start time.
        let filler = vec!["0"; 19].join(" ");
        format!("{pid} ({comm}) S {} {start} 1 2 3\n", &filler[2..])
    }

    fn host(record: &str, start: &str) -> Host {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let proc = tmp.path().join("proc");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(proc.join(PID.to_string())).unwrap();
        std::fs::write(sessions.join(format!("{PID}.json")), record).unwrap();
        std::fs::write(
            proc.join(PID.to_string()).join("stat"),
            stat_line(PID, "claude (x) y", start),
        )
        .unwrap();
        Host {
            _tmp: tmp,
            sessions,
            proc,
        }
    }

    fn record(pid: u32, sid: &str, cwd: &str, start: &str, kind: &str) -> String {
        format!(
            r#"{{"pid":{pid},"sessionId":"{sid}","cwd":"{cwd}","procStart":"{start}","kind":"{kind}","status":"idle"}}"#
        )
    }

    fn run(h: &Host, e: &SessionEntry) -> Option<String> {
        attest_all(std::slice::from_ref(e), Some(&h.sessions), &h.proc)
            .remove(0)
            .session_id
    }

    #[test]
    fn stat_start_time_is_field_22_even_with_spaces_and_parens_in_the_name() {
        let l = stat_line(7, "a b) (c", "999");
        assert_eq!(start_ticks(&l), Some("999"));
        assert_eq!(start_ticks("garbage"), None);
    }

    #[test]
    fn a_good_record_attests_the_session() {
        let h = host(&record(PID, SID, CWD, "777", "interactive"), "777");
        let out = attest_all(
            &[entry("claude", Some(PID), Some(CWD))],
            Some(&h.sessions),
            &h.proc,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "abcd1234");
        assert_eq!(out[0].pane_pid, Some(PID));
        assert_eq!(out[0].harness, Some(Harness::Claude));
        assert_eq!(out[0].cwd.as_deref(), Some(CWD));
        assert_eq!(out[0].session_id.as_deref(), Some(SID));
    }

    #[test]
    fn a_numeric_proc_start_is_accepted() {
        let rec = format!(
            r#"{{"pid":{PID},"sessionId":"{SID}","cwd":"{CWD}","procStart":777,"kind":"interactive"}}"#
        );
        let h = host(&rec, "777");
        assert_eq!(
            run(&h, &entry("claude", Some(PID), Some(CWD))).as_deref(),
            Some(SID)
        );
    }

    #[test]
    fn every_failed_check_attests_nothing() {
        let good = || entry("claude", Some(PID), Some(CWD));
        // pid in the record is not the pane pid
        let h = host(&record(PID + 1, SID, CWD, "777", "interactive"), "777");
        assert_eq!(run(&h, &good()), None, "pid mismatch");
        // cwd differs
        let h = host(&record(PID, SID, "/other", "777", "interactive"), "777");
        assert_eq!(run(&h, &good()), None, "cwd mismatch");
        // stale record: the live process started at another tick
        let h = host(&record(PID, SID, CWD, "777", "interactive"), "778");
        assert_eq!(run(&h, &good()), None, "stale procStart");
        // not an interactive session
        let h = host(&record(PID, SID, CWD, "777", "print"), "777");
        assert_eq!(run(&h, &good()), None, "non-interactive kind");
        // malformed json
        let h = host("{not json", "777");
        assert_eq!(run(&h, &good()), None, "malformed json");
        // path-shaped or empty session ids
        for bad in ["../etc/passwd", "a/b", "a.b", ""] {
            let h = host(&record(PID, bad, CWD, "777", "interactive"), "777");
            assert_eq!(run(&h, &good()), None, "sid {bad:?}");
        }
        // the pane process is gone
        let h = host(&record(PID, SID, CWD, "777", "interactive"), "777");
        std::fs::remove_file(h.proc.join(PID.to_string()).join("stat")).unwrap();
        assert_eq!(run(&h, &good()), None, "no /proc entry");
        // no record at all
        let h = host(&record(PID, SID, CWD, "777", "interactive"), "777");
        std::fs::remove_file(h.sessions.join(format!("{PID}.json"))).unwrap();
        assert_eq!(run(&h, &good()), None, "no record");
    }

    #[test]
    fn only_a_live_claude_terminal_with_a_pid_and_cwd_attests() {
        let h = host(&record(PID, SID, CWD, "777", "interactive"), "777");
        for other in ["omp", "codex", "opencode", "grok"] {
            assert_eq!(
                run(&h, &entry(other, Some(PID), Some(CWD))),
                None,
                "{other}"
            );
        }
        assert_eq!(run(&h, &entry("claude", None, Some(CWD))), None);
        assert_eq!(run(&h, &entry("claude", Some(PID), None)), None);
        let mut dead = entry("claude", Some(PID), Some(CWD));
        dead.pane_dead = true;
        assert_eq!(run(&h, &dead), None);
        let mut stale = entry("claude", Some(PID), Some(CWD));
        stale.stale = true;
        assert_eq!(run(&h, &stale), None);
        // no sessions folder on the host
        assert_eq!(
            attest_all(&[entry("claude", Some(PID), Some(CWD))], None, &h.proc)[0].session_id,
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_record_is_never_followed() {
        let h = host(&record(PID, SID, CWD, "777", "interactive"), "777");
        let real = h.sessions.join("real.json");
        let link = h.sessions.join(format!("{PID}.json"));
        std::fs::rename(&link, &real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(run(&h, &entry("claude", Some(PID), Some(CWD))), None);
    }
    // ---- OMPATTEST ----

    const OSID: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";
    const BOOT: u64 = 1_700_000_000;
    const PTS: u64 = 7;

    /// The kernel's packing of a device number (see `pts_number`).
    fn dev(major: u64, minor: u64) -> u64 {
        (minor & 0xff) | (major << 8) | ((minor & !0xff) << 12)
    }

    struct OmpHost {
        _tmp: tempfile::TempDir,
        agent: PathBuf,
        proc: PathBuf,
        session: PathBuf,
    }

    /// An omp host whose process started `start_secs` after boot, whose
    /// controlling terminal is `tty_nr`, and whose record for `pts-PTS`
    /// holds `record_lines` (the session file path is filled in with `{S}`).
    fn omp_host(tty: u64, start_secs: u64, record_lines: &str) -> OmpHost {
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("agent");
        let proc = tmp.path().join("proc");
        let bucket = agent.join("sessions").join("--work-proj--");
        std::fs::create_dir_all(&bucket).unwrap();
        std::fs::create_dir_all(agent.join("terminal-sessions")).unwrap();
        std::fs::create_dir_all(proc.join(PID.to_string())).unwrap();
        let session = bucket.join(format!("2026-12-24T10-00-00-000Z_{OSID}.jsonl"));
        std::fs::write(&session, "{}\n").unwrap();
        std::fs::write(proc.join("stat"), format!("cpu 1 2 3\nbtime {BOOT}\n")).unwrap();
        let ticks = start_secs * clock_ticks_per_sec();
        let zeros = vec!["0"; 14].join(" ");
        std::fs::write(
            proc.join(PID.to_string()).join("stat"),
            format!("{PID} (omp (x) y) S 1 1 1 {tty} {zeros} {ticks} 0 0\n"),
        )
        .unwrap();
        let rec = agent.join("terminal-sessions").join(format!("pts-{PTS}"));
        std::fs::write(&rec, record_lines.replace("{S}", session.to_str().unwrap())).unwrap();
        // The record was written 100 s after boot, after the process started.
        set_mtime(&rec, BOOT + 100);
        OmpHost {
            _tmp: tmp,
            agent,
            proc,
            session,
        }
    }

    fn set_mtime(p: &Path, unix: u64) {
        std::fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(unix))
            .unwrap();
    }

    fn good_record() -> String {
        format!("{CWD}\n{{S}}\ncwdstat 1 2\n")
    }

    fn omp_run(h: &OmpHost) -> Option<String> {
        attest_all_with(
            &[entry("omp", Some(PID), Some(CWD))],
            None,
            Some(&h.agent),
            &h.proc,
        )
        .remove(0)
        .session_id
    }

    fn good_omp() -> OmpHost {
        omp_host(dev(136, PTS), 50, &good_record())
    }

    #[test]
    fn a_good_omp_record_attests_the_session() {
        let h = good_omp();
        assert_eq!(omp_run(&h).as_deref(), Some(OSID));
        // The optional third line is not required.
        let h = omp_host(dev(136, PTS), 50, &format!("{CWD}\n{{S}}\n"));
        assert_eq!(omp_run(&h).as_deref(), Some(OSID));
        // A higher pts major and a minor above 255 decode too.
        let big = 300;
        let h = omp_host(dev(143, big), 50, &good_record());
        let rec = h.agent.join("terminal-sessions");
        std::fs::rename(
            rec.join(format!("pts-{PTS}")),
            rec.join(format!("pts-{big}")),
        )
        .unwrap();
        assert_eq!(omp_run(&h).as_deref(), Some(OSID), "major 143, minor 300");
    }

    #[test]
    fn pts_number_decodes_the_kernel_packing() {
        assert_eq!(pts_number(dev(136, 0)), Some(0));
        assert_eq!(pts_number(dev(139, 5)), Some(5));
        assert_eq!(pts_number(dev(143, 4000)), Some(4000));
        assert_eq!(pts_number(0), None, "no controlling terminal");
        assert_eq!(pts_number(dev(4, 1)), None, "a virtual console");
        assert_eq!(pts_number(dev(135, 1)), None);
        assert_eq!(pts_number(dev(144, 1)), None);
        assert_eq!(tty_nr("1 (a b) c) S 1 2 3 777 9"), Some(777));
    }

    #[test]
    fn an_omp_terminal_that_fails_any_check_attests_nothing() {
        // another working directory in the record
        let h = omp_host(dev(136, PTS), 50, "/else\n{S}\n");
        assert_eq!(omp_run(&h), None, "cwd");
        // no controlling terminal / not a pts
        let h = omp_host(0, 50, &good_record());
        assert_eq!(omp_run(&h), None, "tty_nr 0");
        let h = omp_host(dev(4, PTS), 50, &good_record());
        assert_eq!(omp_run(&h), None, "not a pts");
        // the terminal's record is for another device number
        let h = omp_host(dev(136, PTS + 1), 50, &good_record());
        assert_eq!(omp_run(&h), None, "no record for this device");
        // the session file is gone
        let h = good_omp();
        std::fs::remove_file(&h.session).unwrap();
        assert_eq!(omp_run(&h), None, "session file missing");
        // a path outside the sessions folder
        let elsewhere = tempfile::tempdir().unwrap();
        let out = elsewhere.path().join(format!("2026_{OSID}.jsonl"));
        std::fs::write(&out, "{}").unwrap();
        let h = omp_host(dev(136, PTS), 50, &format!("{CWD}\n{}\n", out.display()));
        assert_eq!(omp_run(&h), None, "outside the sessions folder");
        // a `..` that stays inside the folder textually
        let h = good_omp();
        let dotted = h
            .agent
            .join("sessions")
            .join("--work-proj--")
            .join("..")
            .join("--work-proj--")
            .join(format!("2026-12-24T10-00-00-000Z_{OSID}.jsonl"));
        std::fs::write(
            h.agent.join("terminal-sessions").join(format!("pts-{PTS}")),
            format!("{CWD}\n{}\n", dotted.display()),
        )
        .unwrap();
        set_mtime(
            &h.agent.join("terminal-sessions").join(format!("pts-{PTS}")),
            BOOT + 100,
        );
        assert_eq!(omp_run(&h), None, "dot-dot");
        // a session id that is not a plain token
        let h = good_omp();
        let bad = h.session.with_file_name("2026_a.b.jsonl");
        std::fs::write(&bad, "{}").unwrap();
        let rec = h.agent.join("terminal-sessions").join(format!("pts-{PTS}"));
        std::fs::write(&rec, format!("{CWD}\n{}\n", bad.display())).unwrap();
        set_mtime(&rec, BOOT + 100);
        assert_eq!(omp_run(&h), None, "bad id");
        // a name that is not `<stamp>_<id>.jsonl`
        let h = good_omp();
        let odd = h.session.with_file_name("nostamp.jsonl");
        std::fs::write(&odd, "{}").unwrap();
        let rec = h.agent.join("terminal-sessions").join(format!("pts-{PTS}"));
        std::fs::write(&rec, format!("{CWD}\n{}\n", odd.display())).unwrap();
        set_mtime(&rec, BOOT + 100);
        assert_eq!(omp_run(&h), None, "no stamp");
        // a one-line record
        let h = omp_host(dev(136, PTS), 50, &format!("{CWD}\n"));
        assert_eq!(omp_run(&h), None, "no session line");
        // an oversized record
        let h = omp_host(
            dev(136, PTS),
            50,
            &format!("{CWD}\n{{S}}\n{}", "x".repeat(70 * 1024)),
        );
        assert_eq!(omp_run(&h), None, "over 64 KiB");
    }

    /// Fails if the process-start check is dropped or the slack is widened: a
    /// record left by an earlier process on the same device is rejected, one
    /// written within the slack of the start is not.
    #[test]
    fn a_record_older_than_the_process_attests_nothing() {
        let h = good_omp(); // process started at boot + 50, record at +100
        let rec = h.agent.join("terminal-sessions").join(format!("pts-{PTS}"));
        set_mtime(&rec, BOOT + 40);
        assert_eq!(omp_run(&h), None, "ten seconds before the process");
        set_mtime(&rec, BOOT + 49);
        assert_eq!(omp_run(&h).as_deref(), Some(OSID), "inside the slack");
        set_mtime(&rec, BOOT + 47);
        assert_eq!(omp_run(&h), None, "just outside the slack");
        // No boot time to measure against: nothing is attested.
        set_mtime(&rec, BOOT + 100);
        std::fs::remove_file(h.proc.join("stat")).unwrap();
        assert_eq!(omp_run(&h), None, "no btime");
    }

    /// omp leaves a record alone that already says the same, so a terminal
    /// opened again on the same device keeps the earlier program's time.
    #[test]
    fn an_older_record_attests_only_the_session_the_pane_was_started_to_resume() {
        let old = |h: &OmpHost| {
            let rec = h.agent.join("terminal-sessions").join(format!("pts-{PTS}"));
            set_mtime(&rec, BOOT - 3_600);
        };
        let input = |h: &OmpHost, to: &str| {
            let fd = h.proc.join(PID.to_string()).join("fd");
            let _ = std::fs::remove_dir_all(&fd);
            std::fs::create_dir_all(&fd).unwrap();
            std::os::unix::fs::symlink(to, fd.join("0")).unwrap();
        };
        let run = |h: &OmpHost, resumed: Option<&str>| {
            let mut e = entry("omp", Some(PID), Some(CWD));
            e.resume_sid = resumed.map(str::to_string);
            attest_all_with(&[e], None, Some(&h.agent), &h.proc)
                .remove(0)
                .session_id
        };
        let device = format!("/dev/pts/{PTS}");
        let h = good_omp();
        old(&h);
        input(&h, &device);
        assert_eq!(run(&h, Some(OSID)).as_deref(), Some(OSID), "resumed");
        // The record alone, or a launch that says another session.
        assert_eq!(run(&h, None), None, "not a resume");
        assert_eq!(run(&h, Some(SID)), None, "resumed another session");
        // omp would name its record otherwise, so a switch would not show here.
        input(&h, "/dev/null");
        assert_eq!(run(&h, Some(OSID)), None, "another input");
        input(&h, &format!("/dev/pts/{}", PTS + 1));
        assert_eq!(run(&h, Some(OSID)), None, "another device");
        // The other checks stay.
        let h = omp_host(dev(136, PTS), 50, "/else\n{S}\n");
        old(&h);
        input(&h, &device);
        assert_eq!(run(&h, Some(OSID)), None, "cwd");
        let h = good_omp();
        old(&h);
        input(&h, &device);
        std::fs::remove_file(&h.session).unwrap();
        assert_eq!(run(&h, Some(OSID)), None, "session file missing");
        // A switch after the resume rewrites the record: it wins over the launch.
        let h = good_omp();
        input(&h, &device);
        assert_eq!(run(&h, Some(SID)).as_deref(), Some(OSID), "switched since");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_omp_record_or_session_file_is_never_followed() {
        let h = good_omp();
        let rec = h.agent.join("terminal-sessions").join(format!("pts-{PTS}"));
        let real = h.agent.join("terminal-sessions").join("real");
        std::fs::rename(&rec, &real).unwrap();
        std::os::unix::fs::symlink(&real, &rec).unwrap();
        assert_eq!(omp_run(&h), None, "symlinked record");
        let h = good_omp();
        let moved = h.session.with_file_name("moved");
        std::fs::rename(&h.session, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &h.session).unwrap();
        assert_eq!(omp_run(&h), None, "symlinked session file");
    }

    #[test]
    fn only_a_live_omp_terminal_with_a_pid_and_cwd_attests_and_claude_is_unchanged() {
        let h = good_omp();
        let run = |e: SessionEntry| {
            attest_all_with(&[e], None, Some(&h.agent), &h.proc)
                .remove(0)
                .session_id
        };
        assert_eq!(run(entry("omp", None, Some(CWD))), None);
        assert_eq!(run(entry("omp", Some(PID), None)), None);
        let mut dead = entry("omp", Some(PID), Some(CWD));
        dead.pane_dead = true;
        assert_eq!(run(dead), None);
        let mut stale = entry("omp", Some(PID), Some(CWD));
        stale.stale = true;
        assert_eq!(run(stale), None);
        // No omp agent folder on the host.
        assert_eq!(
            attest_all_with(&[entry("omp", Some(PID), Some(CWD))], None, None, &h.proc)[0]
                .session_id,
            None
        );
        // Other harnesses are not attested from an omp record.
        assert_eq!(run(entry("codex", Some(PID), Some(CWD))), None);
        // Claude is attested as before, in the same call, beside omp.
        let c = host(&record(PID, SID, CWD, "777", "interactive"), "777");
        let out = attest_all_with(
            &[
                entry("claude", Some(PID), Some(CWD)),
                entry("omp", Some(PID), Some(CWD)),
            ],
            Some(&c.sessions),
            Some(&h.agent),
            &h.proc,
        );
        // The claude entry reads <PID>.json under the claude folder only; its
        // /proc start time is the omp host's, so it attests nothing here, and
        // the omp entry still does.
        assert_eq!(out[0].session_id, None);
        assert_eq!(out[1].session_id.as_deref(), Some(OSID));
        assert_eq!(
            attest_all(
                &[entry("claude", Some(PID), Some(CWD))],
                Some(&c.sessions),
                &c.proc
            )[0]
            .session_id
            .as_deref(),
            Some(SID)
        );
    }
}
