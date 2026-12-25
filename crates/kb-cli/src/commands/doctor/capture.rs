//! `kb doctor --hooks` rows for the capture outcome (CAPFIX).
//!
//! The Claude capture hook (`kb-capture.sh`) writes one host-local marker per
//! session, `<cache>/kb/capture-state-<session key>`, on every capture outcome:
//! `state` (`ok` | `refused` | `failed`), `reason` (`over_cap` | `timeout` |
//! `error`), `bytes`, `at` (unix), `duration_ms` and the `transcript` path. The
//! daemon learns the same outcome from a typed status beat; this module is the
//! host-side twin for a session the daemon has not seen.
//!
//! Rows (all read-only; nothing is written):
//!
//! - one WARN per recently-active session whose newest outcome is `refused` or
//!   `failed`, naming the cause, the transcript size and the session KEY;
//! - one WARN per session with a turn that FINISHED after its last `ok` capture
//!   and has waited for one longer than `KB_DOCTOR_CAPTURE_LAG_SECS` (default
//!   1800). The oldest such turn counts, so a busy session whose captures
//!   stopped is reported too;
//! - one INFO-style PASS line carrying the newest `ok` capture's duration for
//!   its size: the measurement the 240 s mid-turn interval waits on.
//!
//! A marker whose transcript is gone, or whose transcript was last written more
//! than 24 h ago, is ignored. A turn is finished by a main-chain assistant line
//! whose `stop_reason` is set and is neither `tool_use` nor `pause_turn`: no
//! Stop capture can exist before that, and the harness' later bookkeeping lines
//! (titles, hook summaries, file snapshots) say nothing about a turn. For that
//! the END of the transcript is read; neither its path nor any of its text is
//! printed.
//!
//! Known limits, all silent rather than wrong:
//!
//! - a turn that never finishes (interrupted, crashed, still running) is not
//!   reported;
//! - a transcript whose lines carry no `stop_reason` gives no lag row;
//! - a turn that ends while a capture runs, and whose own capture is then lost,
//!   stays unnoticed.

use super::HookCheck;
use kb_core::sessions::{classify_user_text, UserTextClass};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// How long (seconds) a finished turn may wait for a capture before the lag row
/// WARNs, unless overridden.
const DEFAULT_LAG_SECS: i64 = 1800;
/// A transcript untouched for longer than this is not an active session.
const ACTIVE_WINDOW_SECS: i64 = 86_400;
/// How much of a transcript's end is read to reach back to its last capture:
/// first this, then eight times as much, up to [`TAIL_MAX_BYTES`].
const TAIL_FIRST_BYTES: u64 = 64 * 1024;
const TAIL_MAX_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Marker {
    /// The file-name suffix (`hook_sid_key` of the raw session id).
    pub key: String,
    pub state: String,
    pub reason: String,
    pub bytes: Option<u64>,
    pub at: Option<i64>,
    pub duration_ms: Option<u64>,
    pub transcript: Option<PathBuf>,
}

/// One marker plus what the filesystem says about its transcript.
#[derive(Debug, Clone)]
pub(super) struct Observed {
    pub marker: Marker,
    /// Transcript mtime (unix seconds); `None` = the transcript is gone.
    pub transcript_mtime: Option<i64>,
    /// When the oldest turn after the capture finished (unix seconds); `None` =
    /// not looked up (nothing was written after the capture) or none did.
    pub uncaptured_since: Option<i64>,
}

pub(super) fn parse_marker(key: &str, text: &str) -> Marker {
    let mut m = Marker {
        key: key.to_string(),
        state: String::new(),
        reason: String::new(),
        bytes: None,
        at: None,
        duration_ms: None,
        transcript: None,
    };
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k {
            "state" => m.state = v.to_string(),
            "reason" => m.reason = v.to_string(),
            "bytes" => m.bytes = v.parse().ok(),
            "at" => m.at = v.parse().ok(),
            "duration_ms" => m.duration_ms = v.parse().ok(),
            "transcript" if !v.is_empty() => m.transcript = Some(PathBuf::from(v)),
            _ => {}
        }
    }
    m
}

fn lag_secs_from_env() -> i64 {
    std::env::var("KB_DOCTOR_CAPTURE_LAG_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_LAG_SECS)
}

fn mtime_secs(p: &Path) -> Option<i64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(d.as_secs()).ok()
}

/// A transcript line that is part of a turn.
struct TurnLine {
    at: i64,
    /// The line finishes the turn (see the module doc).
    ends: bool,
}

/// Parse one transcript line that is part of a turn. `None` for the harness'
/// bookkeeping lines, a compaction summary and synthetic lines (`isMeta`,
/// slash-command echoes, API-error notices): none of them is a turn a capture
/// could have missed.
fn turn_line(line: &[u8]) -> Option<TurnLine> {
    let v: serde_json::Value = serde_json::from_slice(line).ok()?;
    let flag = |k: &str| v.get(k).and_then(|x| x.as_bool()) == Some(true);
    if flag("isCompactSummary") || flag("isMeta") || flag("isApiErrorMessage") {
        return None;
    }
    let msg = v.get("message")?;
    let ends = match v.get("type")?.as_str()? {
        "assistant" => {
            if msg.get("model").and_then(|m| m.as_str()) == Some("<synthetic>") {
                return None;
            }
            let stop = msg.get("stop_reason").and_then(|s| s.as_str());
            !flag("isSidechain") && stop.is_some_and(|s| s != "tool_use" && s != "pause_turn")
        }
        "user" => {
            let content = msg.get("content")?;
            let text = content.as_str().or_else(|| {
                let first = content.as_array()?.first()?;
                first.get("text")?.as_str()
            });
            let source = v.get("promptSource").and_then(|s| s.as_str());
            if text.is_some_and(|t| classify_user_text(t, false, source) != UserTextClass::Real) {
                return None;
            }
            false
        }
        _ => return None,
    };
    let at = v.get("timestamp")?.as_str()?;
    let at = chrono::DateTime::parse_from_rfc3339(at).ok()?.timestamp();
    Some(TurnLine { at, ends })
}

/// When the oldest turn of `transcript` that finished after `at` did so. Reads
/// from the end, back to any turn line that is not newer than `at`.
fn uncaptured_since(transcript: &Path, at: i64) -> Option<i64> {
    let mut f = std::fs::File::open(transcript).ok()?;
    let len = f.metadata().ok()?.len();
    let mut size = TAIL_FIRST_BYTES;
    loop {
        let start = len.saturating_sub(size);
        f.seek(SeekFrom::Start(start)).ok()?;
        let mut tail = Vec::new();
        f.by_ref().take(len - start).read_to_end(&mut tail).ok()?;
        // A line cut by the start of the block does not parse; the next,
        // larger block holds it whole.
        let mut since: Option<i64> = None;
        let mut reached = start == 0 || size >= TAIL_MAX_BYTES;
        for t in tail.split(|b| *b == b'\n').filter_map(turn_line) {
            if t.at <= at {
                reached = true;
            } else if t.ends {
                since = Some(since.map_or(t.at, |s| s.min(t.at)));
            }
        }
        if reached {
            return since;
        }
        size *= 8;
    }
}

/// Read every marker under `<cache>/kb` and look at its transcript.
fn observe(cache_dir: &Path, now: i64) -> Vec<Observed> {
    let Ok(rd) = std::fs::read_dir(cache_dir.join("kb")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(key) = name.strip_prefix("capture-state-") else {
            continue;
        };
        if key.ends_with(".tmp") || key.contains(".tmp") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else {
            continue;
        };
        let marker = parse_marker(key, &text);
        let transcript_mtime = marker.transcript.as_deref().and_then(mtime_secs);
        let uncaptured_since = match (&marker.transcript, marker.at, transcript_mtime) {
            (Some(t), Some(at), Some(tm)) if tm > at && now - tm <= ACTIVE_WINDOW_SECS => {
                uncaptured_since(t, at)
            }
            _ => None,
        };
        out.push(Observed {
            marker,
            transcript_mtime,
            uncaptured_since,
        });
    }
    out.sort_by(|a, b| a.marker.key.cmp(&b.marker.key));
    out
}

/// The capture rows for this host (filesystem only).
pub(super) fn capture_checks(cache_dir: Option<&Path>, now: i64) -> Vec<HookCheck> {
    let Some(cache_dir) = cache_dir else {
        return vec![HookCheck::skip(
            "capture-outcome",
            "could not resolve a cache dir - neither XDG_CACHE_HOME nor HOME is set",
        )];
    };
    decide_capture(&observe(cache_dir, now), now, lag_secs_from_env())
}

fn bytes_text(b: Option<u64>) -> String {
    match b {
        Some(n) => format!("{:.1} MiB", n as f64 / 1_048_576.0),
        None => "unknown size".to_string(),
    }
}

/// Pure decision over the observed markers.
pub(super) fn decide_capture(obs: &[Observed], now: i64, lag_secs: i64) -> Vec<HookCheck> {
    let mut rows = Vec::new();
    let mut live = 0usize;
    let mut newest_ok: Option<&Observed> = None;
    for o in obs {
        let Some(tm) = o.transcript_mtime else {
            continue; // the transcript is gone: nothing to be behind
        };
        if now - tm > ACTIVE_WINDOW_SECS {
            continue;
        }
        live += 1;
        let m = &o.marker;
        match m.state.as_str() {
            "refused" | "failed" => {
                let cause = match (m.state.as_str(), m.reason.as_str()) {
                    ("refused", "over_cap") => {
                        "transcript over the 48 MiB capture cap and could not be segmented"
                            .to_string()
                    }
                    (_, "timeout") => "capture timed out".to_string(),
                    (s, "") => format!("capture {s}"),
                    (s, r) => format!("capture {s} ({r})"),
                };
                rows.push(
                    HookCheck::warn(
                        format!("capture-{}-{}", m.state, m.key),
                        format!(
                            "session {}: {cause}; {} - the Conversation view stays on the last landed capture",
                            m.key,
                            bytes_text(m.bytes),
                        ),
                    )
                    .with_fix(if m.reason == "over_cap" {
                        "a Claude transcript over the cap is normally captured in segments: check that `kb` is on the hook's PATH and recent enough for `kb sessions segment-plan --harness claude`, or that KB_CAPTURE_CLAUDE_SEGMENTS is not 0; otherwise start a fresh session (or compact it). The engine refuses a transcript over the cap by design, the cap is not raised"
                    } else {
                        "run `kb sessions capture --replay-spool` once kb is healthy; the failed transcript is parked in the private spool. A transcript past one segment is not parked: it is captured again only if the session has another turn"
                    }),
                );
            }
            "ok" => {
                if let Some(at) = m.at {
                    let behind = o.uncaptured_since.map_or(0, |since| now - since);
                    if behind > lag_secs {
                        rows.push(HookCheck::warn(
                            format!("capture-lag-{}", m.key),
                            format!(
                                "session {}: a turn that ended {} min ago has not been captured (limit {} min)",
                                m.key,
                                behind / 60,
                                lag_secs / 60,
                            ),
                        ).with_fix(
                            "check that the Stop hook runs and that `kb` is on its PATH",
                        ));
                    }
                    if newest_ok.is_none_or(|n| n.marker.at.unwrap_or(0) < at) {
                        newest_ok = Some(o);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(o) = newest_ok {
        if let Some(ms) = o.marker.duration_ms {
            rows.push(HookCheck::pass(
                "capture-duration",
                format!(
                    "last ok capture took {ms} ms for {} (the measurement the 240 s mid-turn interval waits on)",
                    bytes_text(o.marker.bytes),
                ),
            ));
        }
    }
    if rows.iter().all(|r| r.id == "capture-duration") {
        rows.insert(
            0,
            if live == 0 {
                HookCheck::skip(
                    "capture-outcome",
                    "no capture outcome recorded for a recently active session on this host",
                )
            } else {
                HookCheck::pass(
                    "capture-outcome",
                    format!("{live} recently active session(s): captures landed, none refused, failed or lagging"),
                )
            },
        );
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::super::{strict_exit_code, CheckStatus};
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn obs(state: &str, reason: &str, at: i64, transcript_mtime: Option<i64>) -> Observed {
        Observed {
            marker: Marker {
                key: "sess-1".into(),
                state: state.into(),
                reason: reason.into(),
                bytes: Some(60_000_000),
                at: Some(at),
                duration_ms: Some(1500),
                transcript: Some(PathBuf::from("/private/path/t.jsonl")),
            },
            transcript_mtime,
            uncaptured_since: None,
        }
    }

    fn statuses(rows: &[HookCheck]) -> Vec<(String, CheckStatus)> {
        rows.iter().map(|r| (r.id.clone(), r.status)).collect()
    }

    #[test]
    fn a_refused_marker_warns_with_cause_size_and_key_never_the_path() {
        let rows = decide_capture(
            &[obs("refused", "over_cap", NOW - 60, Some(NOW - 30))],
            NOW,
            1800,
        );
        let w = rows
            .iter()
            .find(|r| r.status == CheckStatus::Warn)
            .expect("a WARN");
        assert_eq!(w.id, "capture-refused-sess-1");
        assert!(
            w.detail.contains("over the 48 MiB capture cap"),
            "{}",
            w.detail
        );
        // CAPSEG: the refusal now means segmentation itself was impossible.
        assert!(w.detail.contains("could not be segmented"), "{}", w.detail);
        assert!(
            w.detail.contains("sess-1") && w.detail.contains("57.2 MiB"),
            "{}",
            w.detail
        );
        for r in &rows {
            assert!(!r.detail.contains("/private/path"), "{}", r.detail);
            assert!(!r.fix.clone().unwrap_or_default().contains("/private/path"));
        }
        assert_eq!(strict_exit_code(&rows, true), 1);
        assert_eq!(strict_exit_code(&rows, false), 0);
    }

    #[test]
    fn a_failed_marker_warns_with_its_reason() {
        let rows = decide_capture(
            &[obs("failed", "timeout", NOW - 60, Some(NOW - 30))],
            NOW,
            1800,
        );
        let w = rows.iter().find(|r| r.status == CheckStatus::Warn).unwrap();
        assert_eq!(w.id, "capture-failed-sess-1");
        assert!(w.detail.contains("timed out"), "{}", w.detail);
        let rows = decide_capture(
            &[obs("failed", "error", NOW - 60, Some(NOW - 30))],
            NOW,
            1800,
        );
        assert!(rows
            .iter()
            .any(|r| r.detail.contains("capture failed (error)")));
    }

    #[test]
    fn an_ok_capture_warns_only_when_a_finished_turn_waited_past_the_limit() {
        let rows = |since: Option<i64>| {
            let mut o = obs("ok", "", NOW - 9000, Some(NOW - 100));
            o.uncaptured_since = since;
            decide_capture(&[o], NOW, 1800)
        };
        let lagging = rows(Some(NOW - 3900));
        let w = lagging
            .iter()
            .find(|r| r.status == CheckStatus::Warn)
            .expect("lag WARN");
        assert_eq!(w.id, "capture-lag-sess-1");
        assert!(w.detail.contains("ended 65 min ago"), "{}", w.detail);
        assert!(!w.detail.contains("/private/path"), "{}", w.detail);
        let fine = rows(Some(NOW - 900));
        assert!(
            fine.iter().all(|r| r.status != CheckStatus::Warn),
            "{:?}",
            statuses(&fine)
        );
        // exactly at the limit is not past it
        let edge = rows(Some(NOW - 1800));
        assert!(edge.iter().all(|r| r.status != CheckStatus::Warn));
        // an old capture with no finished turn behind it is not late
        assert!(rows(None).iter().all(|r| r.status != CheckStatus::Warn));
        assert_eq!(strict_exit_code(&fine, true), 0);
    }

    #[test]
    fn a_capture_newer_than_the_transcript_or_a_gone_or_idle_transcript_is_ignored() {
        // at newer than the transcript's last write: never behind
        let newer = decide_capture(&[obs("ok", "", NOW - 10, Some(NOW - 500))], NOW, 1800);
        assert!(newer.iter().all(|r| r.status != CheckStatus::Warn));
        // gone transcript: even a refusal is not news
        let gone = decide_capture(&[obs("refused", "over_cap", NOW - 60, None)], NOW, 1800);
        assert!(gone.iter().all(|r| r.status != CheckStatus::Warn));
        assert_eq!(gone[0].status, CheckStatus::Skip);
        // transcript idle for more than a day: not an active session
        let old = decide_capture(
            &[obs(
                "refused",
                "over_cap",
                NOW - 200_000,
                Some(NOW - 100_000),
            )],
            NOW,
            1800,
        );
        assert!(old.iter().all(|r| r.status != CheckStatus::Warn));
    }

    #[test]
    fn the_duration_line_reports_the_newest_ok_without_changing_status() {
        let mut a = obs("ok", "", NOW - 500, Some(NOW - 400));
        a.marker.key = "a".into();
        a.marker.duration_ms = Some(900);
        let mut b = obs("ok", "", NOW - 100, Some(NOW - 50));
        b.marker.key = "b".into();
        b.marker.duration_ms = Some(2500);
        let rows = decide_capture(&[a, b], NOW, 1800);
        let d = rows.iter().find(|r| r.id == "capture-duration").unwrap();
        assert_eq!(d.status, CheckStatus::Pass);
        assert!(d.detail.contains("2500 ms"), "{}", d.detail);
        assert_eq!(strict_exit_code(&rows, true), 0);
    }

    #[test]
    fn markers_parse_and_an_unknown_line_is_ignored() {
        let m = parse_marker(
            "k",
            "state=refused\nreason=over_cap\nbytes=5\nat=7\nduration_ms=9\ntranscript=/x/y\nextra=1\ngarbage\n",
        );
        assert_eq!(
            (
                m.state.as_str(),
                m.reason.as_str(),
                m.bytes,
                m.at,
                m.duration_ms
            ),
            ("refused", "over_cap", Some(5), Some(7), Some(9))
        );
        assert_eq!(m.transcript, Some(PathBuf::from("/x/y")));
    }

    #[test]
    fn capture_checks_reads_the_markers_under_the_cache_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let kb = tmp.path().join("kb");
        std::fs::create_dir_all(&kb).unwrap();
        let t = tmp.path().join("t.jsonl");
        std::fs::write(&t, "x").unwrap();
        let now = chrono::Utc::now().timestamp();
        std::fs::write(
            kb.join("capture-state-s1"),
            format!(
                "state=refused\nreason=over_cap\nbytes=60000000\nat={}\nduration_ms=0\ntranscript={}\n",
                now,
                t.display()
            ),
        )
        .unwrap();
        // a half-written tmp file is never read
        std::fs::write(kb.join("capture-state-s2.123.tmp"), "state=refused\n").unwrap();
        let rows = capture_checks(Some(tmp.path()), now);
        assert_eq!(
            rows.iter()
                .filter(|r| r.status == CheckStatus::Warn)
                .count(),
            1,
            "{:?}",
            statuses(&rows)
        );
        assert_eq!(capture_checks(None, now)[0].status, CheckStatus::Skip);
    }

    /// One transcript line `secs` after the capture of [`lag_rows`].
    fn line(kind: &str, secs: i64, rest: &str) -> String {
        let at = chrono::DateTime::from_timestamp(NOW + secs, 0).unwrap();
        format!(
            "{{\"type\":\"{kind}\",\"timestamp\":\"{}\"{rest}}}\n",
            at.to_rfc3339()
        )
    }
    const USER: &str = r#","message":{"role":"user","content":"hi"}"#;
    const TOOL_RESULT: &str = r#","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"a","content":"ok"}]}"#;
    const REPLY: &str = r#","message":{"role":"assistant","model":"m","content":[]}"#;
    const CALL: &str =
        r#","message":{"role":"assistant","model":"m","stop_reason":"tool_use","content":[]}"#;
    const DONE: &str =
        r#","message":{"role":"assistant","model":"m","stop_reason":"end_turn","content":[]}"#;

    /// The ids of the rows, `now` seconds after the capture, for a transcript
    /// of `lines` that was just written.
    fn lag_rows(now: i64, lines: &[String]) -> Vec<String> {
        let now = NOW + now;
        let tmp = tempfile::tempdir().unwrap();
        let kb = tmp.path().join("kb");
        std::fs::create_dir_all(&kb).unwrap();
        let t = tmp.path().join("t.jsonl");
        std::fs::write(&t, lines.concat()).unwrap();
        let written = std::time::UNIX_EPOCH + std::time::Duration::from_secs(now as u64);
        let f = std::fs::File::options().append(true).open(&t).unwrap();
        f.set_modified(written).unwrap();
        std::fs::write(
            kb.join("capture-state-s1"),
            format!("state=ok\nat={NOW}\ntranscript={}\n", t.display()),
        )
        .unwrap();
        decide_capture(&observe(tmp.path(), now), now, 1800)
            .into_iter()
            .map(|r| r.id)
            .collect()
    }

    #[test]
    fn lines_that_are_no_turn_do_not_make_a_capture_late() {
        let turns = [line("user", -90, USER), line("assistant", -60, REPLY)];
        let harness = [
            line("system", 7000, r#","subtype":"away_summary","content":"x""#),
            line("user", 7000, &format!(r#","isCompactSummary":true{USER}"#)),
            line("user", 7000, &format!(r#","isMeta":true{USER}"#)),
            line(
                "user",
                7000,
                r#","message":{"role":"user","content":"<command-name>/model</command-name>"}"#,
            ),
            line(
                "assistant",
                7000,
                r#","message":{"role":"assistant","model":"<synthetic>","content":[]}"#,
            ),
            "{\"type\":\"last-prompt\",\"lastPrompt\":\"x\"}\n".to_string(),
        ];
        assert_eq!(
            lag_rows(10_000, &[&turns[..], &harness[..]].concat()),
            ["capture-outcome"]
        );
        // No turn at all: nothing can be said, so nothing is.
        assert_eq!(lag_rows(10_000, &harness), ["capture-outcome"]);
        assert_eq!(
            lag_rows(10_000, &["not json\n".to_string()]),
            ["capture-outcome"]
        );
    }

    #[test]
    fn a_turn_running_after_a_long_pause_is_not_late() {
        let resumed = 8 * 3600;
        let mut lines = vec![
            line("user", -90, USER),
            line("assistant", -60, DONE),
            line("user", resumed, USER),
            line("assistant", resumed + 10, CALL),
            line("user", resumed + 30, TOOL_RESULT),
            line("assistant", resumed + 50, CALL),
        ];
        assert_eq!(lag_rows(resumed + 60, &lines), ["capture-outcome"]);
        // Finished: its own capture has the limit's time to land.
        let done = resumed + 100;
        lines.push(line("assistant", done, DONE));
        assert_eq!(lag_rows(done + 60, &lines), ["capture-outcome"]);
        assert_eq!(lag_rows(done + 1800, &lines), ["capture-outcome"]);
        assert_eq!(lag_rows(done + 31 * 60, &lines), ["capture-lag-s1"]);
    }

    #[test]
    fn the_oldest_uncaptured_turn_sets_the_lag() {
        // A busy session whose captures stopped: its newest turn is always
        // recent.
        let busy: Vec<String> = (0..=12)
            .flat_map(|i| {
                [
                    line("user", i * 300 - 60, USER),
                    line("assistant", i * 300 - 10, DONE),
                ]
            })
            .collect();
        assert_eq!(lag_rows(3650, &busy), ["capture-lag-s1"]);
        // One short turn soon after the capture, then nothing.
        let short = [line("user", 240, USER), line("assistant", 300, DONE)];
        assert_eq!(lag_rows(3600, &short), ["capture-lag-s1"]);
        // The old finish lies further back than the first block; the newest,
        // recent one is inside it.
        let filler = format!(r#","x":"{}""#, "z".repeat(TAIL_FIRST_BYTES as usize));
        let far = [
            line("user", -60, USER),
            line("assistant", 300, DONE),
            line("attachment", 400, &filler),
            line("assistant", 3590, DONE),
        ];
        assert_eq!(lag_rows(3600, &far), ["capture-lag-s1"]);
    }

    #[test]
    fn only_a_main_chain_stop_reason_finishes_a_turn() {
        let reply = |stop: &str| {
            format!(r#","message":{{"role":"assistant","model":"m"{stop},"content":[]}}"#)
        };
        for stop in ["end_turn", "max_tokens", "stop_sequence"] {
            let l = line(
                "assistant",
                100,
                &reply(&format!(r#","stop_reason":"{stop}""#)),
            );
            assert_eq!(lag_rows(10_000, &[l]), ["capture-lag-s1"], "{stop}");
        }
        for rest in [
            reply(""),
            reply(r#","stop_reason":null"#),
            reply(r#","stop_reason":"tool_use""#),
            reply(r#","stop_reason":"pause_turn""#),
            format!(r#","isSidechain":true{DONE}"#),
            format!(r#","isApiErrorMessage":true{DONE}"#),
            DONE.replace(r#""m""#, r#""<synthetic>""#),
        ] {
            let l = line("assistant", 100, &rest);
            assert_eq!(lag_rows(10_000, &[l]), ["capture-outcome"], "{rest}");
        }
    }

    #[test]
    fn a_turn_after_the_capture_is_found_behind_later_lines() {
        // More bookkeeping after the turn than the first and second block hold,
        // and a turn that is larger than the first block itself.
        let long = format!(
            r#","message":{{"role":"assistant","model":"m","stop_reason":"end_turn","content":[{{"type":"text","text":"{}"}}]}}"#,
            "y".repeat(TAIL_FIRST_BYTES as usize * 2)
        );
        let noise = line(
            "attachment",
            7000,
            &format!(r#","x":"{}""#, "z".repeat(60_000)),
        );
        for later in [0, 1, 20] {
            let mut lines = vec![line("user", -90, USER), line("assistant", 6000, &long)];
            lines.extend(std::iter::repeat_n(noise.clone(), later));
            assert_eq!(
                lag_rows(10_000, &lines),
                ["capture-lag-s1"],
                "{later} later lines"
            );
        }
        // A tool result is part of a turn, but does not finish it.
        let tool = [line("user", 6000, TOOL_RESULT)];
        assert_eq!(lag_rows(10_000, &tool), ["capture-outcome"]);
    }
}
