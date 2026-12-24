//! `kb doctor --hooks` rows for files a killed capture left behind.
//!
//! - `capture-spool-tmp`: `hook_spool_put` (kb-hook-lib.sh) copies the RAW
//!   transcript to `<spool>/.<key>.jsonl.tmp.<pid>` and then renames it. A hook
//!   killed during the copy leaves that file: unscrubbed text no replay ever
//!   looks at, which the `outbox` row (it counts `*.jsonl`) cannot see. `--fix`
//!   removes the ones older than [`SPOOL_TMP_MIN_AGE_SECS`]; a finished spool
//!   item is never touched.
//! - `capture-intent`: a turn end handed to the detached capture worker that no
//!   capture has covered yet (`<capture-locks>/<key>.intent*`). The hooks retry
//!   those themselves, so the row is read-only. An intent they give up while its
//!   transcript still exists becomes a failed capture: `capture.rs` reports it.
//!
//! Directory listings and `stat` only: no file is opened.

use super::{fmt_age, HookCheck};
use std::path::{Path, PathBuf};

/// A spool copy takes seconds; one untouched for an hour has no writer.
const SPOOL_TMP_MIN_AGE_SECS: i64 = 3_600;
/// Longer than the worker's budget plus a wait for the lock, so a capture in
/// progress is not reported.
const INTENT_MIN_AGE_SECS: i64 = 900;

#[derive(Debug, Clone)]
struct OldFile {
    path: PathBuf,
    age_secs: i64,
    bytes: u64,
}

/// Regular files in `dir` whose name satisfies `wanted` and whose mtime is at
/// least `min_age` old, by path. Best-effort: what cannot be read is skipped.
fn old_files(dir: &Path, wanted: fn(&str) -> bool, min_age: i64, now: i64) -> Vec<OldFile> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<OldFile> = rd
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(wanted))
        .filter_map(|e| {
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            let mtime = meta.modified().ok()?;
            let secs = mtime.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
            Some(OldFile {
                path: e.path(),
                age_secs: now - i64::try_from(secs).ok()?,
                bytes: meta.len(),
            })
        })
        .filter(|f| f.age_secs >= min_age)
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// `.<key>.jsonl.tmp.<pid>`, the staging name of `hook_spool_put`.
fn is_spool_tmp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|n| n.rsplit_once(".jsonl.tmp."))
        .is_some_and(|(key, pid)| {
            !key.is_empty() && !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())
        })
}

/// `<key>.intent` or `<key>.intent-run.<pid>`, not their `.tmp.` staging files.
fn is_intent(name: &str) -> bool {
    !name.contains(".tmp.") && (name.ends_with(".intent") || name.contains(".intent-run."))
}

/// `--fix`: remove the abandoned staging copies; returns how many went.
pub(super) fn gc_spool_tmp(spool: &Path, now: i64) -> usize {
    old_files(spool, is_spool_tmp, SPOOL_TMP_MIN_AGE_SECS, now)
        .iter()
        .filter(|f| std::fs::remove_file(&f.path).is_ok())
        .count()
}

/// `removed` is `Some(n)` when `--fix` ran; the scan here is made after it.
pub(super) fn spool_tmp_check(spool: Option<&Path>, now: i64, removed: Option<usize>) -> HookCheck {
    const ID: &str = "capture-spool-tmp";
    let Some(spool) = spool else {
        return HookCheck::skip(ID, "could not resolve the capture spool dir");
    };
    let left = old_files(spool, is_spool_tmp, SPOOL_TMP_MIN_AGE_SECS, now);
    let gone = removed.filter(|n| *n > 0);
    if left.is_empty() {
        return HookCheck::pass(
            ID,
            match gone {
                Some(n) => format!("removed {n} abandoned temporary transcript(s) (--fix)"),
                None => "no abandoned temporary transcript in the capture spool".to_string(),
            },
        );
    }
    let mib = left.iter().map(|f| f.bytes).sum::<u64>() as f64 / 1_048_576.0;
    let oldest = left.iter().map(|f| f.age_secs).max().unwrap_or(0);
    let c = HookCheck::warn(
        ID,
        format!(
            "{} abandoned temporary raw transcript(s) in {} ({mib:.1} MiB, oldest {}): a capture was killed while parking them, they are unscrubbed and never replayed",
            left.len(),
            spool.display(),
            fmt_age(oldest),
        ),
    );
    if removed.is_some() {
        c.with_fix("--fix could not remove them: check the permissions of the spool dir")
    } else {
        c.with_fix("kb doctor --hooks --fix removes them")
    }
}

/// Turn ends no capture has covered yet.
pub(super) fn intent_check(locks: Option<&Path>, now: i64) -> HookCheck {
    const ID: &str = "capture-intent";
    let Some(locks) = locks else {
        return HookCheck::skip(ID, "could not resolve the capture lock dir");
    };
    let left = old_files(locks, is_intent, INTENT_MIN_AGE_SECS, now);
    if left.is_empty() {
        return HookCheck::pass(
            ID,
            "no capture intent has been left untouched for more than 15 minutes",
        );
    }
    let oldest = left.iter().map(|f| f.age_secs).max().unwrap_or(0);
    HookCheck::warn(
        ID,
        format!(
            "{} session(s) ended a turn whose detached capture did not finish (oldest {})",
            left.len(),
            fmt_age(oldest),
        ),
    )
    .with_fix(
        "nothing to do: the next captured turn or session start on this host retries them, one at a time; if the row stays, check that `kb` is on the hooks' PATH",
    )
}

#[cfg(test)]
mod tests {
    use super::super::CheckStatus;
    use super::*;

    fn dir_with(names: &[&str]) -> (tempfile::TempDir, i64) {
        let tmp = tempfile::tempdir().unwrap();
        for n in names {
            std::fs::write(tmp.path().join(n), "raw").unwrap();
        }
        (tmp, chrono::Utc::now().timestamp())
    }

    const TMP: &str = ".0a1b-sess.jsonl.tmp.4242";

    #[test]
    fn an_old_temporary_transcript_is_reported_and_fix_removes_only_it() {
        let (d, now) = dir_with(&[
            TMP,
            "0a1b-sess.jsonl",
            "0a1b-sess.meta",
            ".jsonl.tmp.1",
            ".x.jsonl.tmp.old",
            "x.jsonl.tmp.7",
        ]);
        let spool = d.path();
        let later = now + SPOOL_TMP_MIN_AGE_SECS + 5;

        // Fresh: a copy may be running.
        assert_eq!(
            spool_tmp_check(Some(spool), now, None).status,
            CheckStatus::Pass
        );
        assert_eq!(gc_spool_tmp(spool, now), 0);

        let c = spool_tmp_check(Some(spool), later, None);
        assert_eq!(c.status, CheckStatus::Warn, "{}", c.detail);
        assert!(c.detail.starts_with("1 abandoned"), "{}", c.detail);
        assert!(!c.detail.contains("0a1b"), "names a session: {}", c.detail);
        assert_eq!(
            c.fix.as_deref(),
            Some("kb doctor --hooks --fix removes them")
        );

        let n = gc_spool_tmp(spool, later);
        assert_eq!(n, 1);
        assert!(!spool.join(TMP).exists());
        assert_eq!(std::fs::read_dir(spool).unwrap().count(), 5);
        let c = spool_tmp_check(Some(spool), later, Some(n));
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("removed 1"), "{}", c.detail);
    }

    #[test]
    fn a_missing_or_unknown_spool_is_not_a_finding() {
        let (d, now) = dir_with(&[]);
        let missing = d.path().join("none");
        assert_eq!(
            spool_tmp_check(Some(&missing), now, None).status,
            CheckStatus::Pass
        );
        assert_eq!(spool_tmp_check(None, now, None).status, CheckStatus::Skip);
        assert_eq!(intent_check(None, now).status, CheckStatus::Skip);
    }

    #[test]
    fn an_intent_no_capture_covered_is_reported_once_it_is_old() {
        let (d, now) = dir_with(&[
            "k1.intent",
            "k2.intent-run.99",
            "k3.intent.tmp.9",
            "k4.cap.lock",
        ]);
        let c = intent_check(Some(d.path()), now);
        assert_eq!(c.status, CheckStatus::Pass);
        // Only the files' age is known here, not that every turn was captured.
        assert!(c.detail.contains("15 minutes"), "{}", c.detail);
        assert!(!c.detail.contains("captured"), "{}", c.detail);
        let c = intent_check(Some(d.path()), now + INTENT_MIN_AGE_SECS + 5);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.starts_with("2 session(s)"), "{}", c.detail);
    }
}
