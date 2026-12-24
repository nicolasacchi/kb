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
//! Anything else is `session_id: null`, never an error: an old file layout,
//! a missing file or a different harness just means "cannot attest".
//! READ-ONLY; nothing is cached or written.

use std::path::{Path, PathBuf};

use crate::runner::discovery::SessionEntry;
use crate::runner::tail::valid_session_id;
use crate::wire::{Harness, TermSessionEntry};

/// The per-process record is a few hundred bytes; anything larger is not one.
const RECORD_MAX_BYTES: u64 = 64 * 1024;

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
fn start_ticks(stat: &str) -> Option<&str> {
    let rest = &stat[stat.rfind(')')? + 1..];
    // After the `)` the first field is field 3 (the state), so field 22 is
    // the 20th (index 19).
    rest.split_whitespace().nth(19)
}

/// Attest every entry. `sessions` is the Claude `sessions` folder (`None`
/// attests nothing), `proc_root` is `/proc` (injected for tests).
pub fn attest_all(
    entries: &[SessionEntry],
    sessions: Option<&Path>,
    proc_root: &Path,
) -> Vec<TermSessionEntry> {
    entries
        .iter()
        .map(|e| TermSessionEntry {
            id: e.id.clone(),
            pane_pid: e.pane_pid,
            harness: e.harness.as_deref().and_then(Harness::parse),
            cwd: e.cwd.clone(),
            session_id: sessions.and_then(|dir| attest_one(e, dir, proc_root)),
        })
        .collect()
}

fn attest_one(entry: &SessionEntry, sessions: &Path, proc_root: &Path) -> Option<String> {
    // 1. Claude only; a dead or unanswering terminal attests nothing.
    if entry.harness.as_deref() != Some("claude") || entry.stale || entry.pane_dead {
        return None;
    }
    let pane_pid = entry.pane_pid.filter(|p| *p > 0)?;
    let cwd = entry.cwd.as_deref().filter(|c| !c.is_empty())?;
    // 2. The harness's own record for exactly this pid.
    let path = sessions.join(format!("{pane_pid}.json"));
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > RECORD_MAX_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    if v.get("pid").and_then(serde_json::Value::as_u64) != Some(u64::from(pane_pid)) {
        return None;
    }
    if v.get("kind").and_then(serde_json::Value::as_str) != Some("interactive") {
        return None;
    }
    let sid = v.get("sessionId").and_then(serde_json::Value::as_str)?;
    if !valid_session_id(sid) {
        return None;
    }
    // 4. The record's cwd is the terminal's launch cwd.
    if v.get("cwd").and_then(serde_json::Value::as_str) != Some(cwd) {
        return None;
    }
    // 3. The process is alive and is the one that wrote the record.
    let proc_start = match v.get("procStart")? {
        serde_json::Value::String(s) => s.trim().to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let stat = std::fs::read_to_string(proc_root.join(pane_pid.to_string()).join("stat")).ok()?;
    if proc_start.is_empty() || start_ticks(&stat) != Some(proc_start.as_str()) {
        return None;
    }
    Some(sid.to_string())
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
}
