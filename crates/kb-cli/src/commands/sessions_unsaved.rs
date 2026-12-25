//! Sessions whose agent stopped writing them to their own file, as this host
//! knows them.
//!
//! omp can lose the right to write a session's file and go on working. The omp
//! extension (`kb-omp.ts`) then keeps a copy of the whole session in omp's own
//! format, `<dir>/<session id>.jsonl`, and a note beside it. For Claude Code a
//! hook (`kb-beat.sh`) can only notice that the transcript stopped growing, so
//! there is a note and no copy. A copy that an earlier run of the session left
//! is kept as `<session id>.<ms>.jsonl`.
//!
//! `kb doctor --hooks` lists what is still behind; `kb sessions recover <id>
//! --saved-copy` writes a copy out as a file omp can open. Nothing here writes
//! to an agent's own file.

use anyhow::{bail, Context, Result};
use kb_core::timeparse::parse_iso_utc;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// How much of the end of a session file is read to find its last entry: the
/// same bound the extension uses.
const TAIL_MAX: u64 = 16 * 1024 * 1024;

/// What is read first where one small entry is enough.
const TAIL_FIRST: u64 = 256 * 1024;

/// Where the copies and notes live: the rule of `kb-hook-lib.sh`
/// `hook_unsaved_dir`.
pub(crate) fn unsaved_dir() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(p) = env("KB_UNSAVED_DIR") {
        return Some(p);
    }
    if let Some(p) = env("KB_CACHE_DIR") {
        return Some(p.join("unsaved-sessions"));
    }
    if let Some(p) = env("XDG_CACHE_HOME") {
        return Some(p.join("kb").join("unsaved-sessions"));
    }
    env("HOME").map(|h| h.join(".cache").join("kb").join("unsaved-sessions"))
}

/// One `<name>.note`: `key=value` lines a hook wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Note {
    /// The file stem: what `--saved-copy` takes.
    pub name: String,
    pub harness: String,
    /// The agent's own session file. Read, never printed.
    pub file: PathBuf,
    /// Unix second of the first thing missing from `file`.
    pub since: Option<i64>,
    /// The size `file` stopped at (Claude only).
    pub bytes: Option<u64>,
    /// The copy beside the note, when there is one.
    pub copy: Option<PathBuf>,
    /// When the note was last written.
    pub at: i64,
}

fn parse_note(name: &str, text: &str, copy: Option<PathBuf>, at: i64) -> Option<Note> {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.split_once('=').filter(|(k, _)| *k == key))
            .map(|(_, v)| v)
            .filter(|v| !v.is_empty())
    };
    Some(Note {
        name: name.to_string(),
        harness: get("harness")?.to_string(),
        file: PathBuf::from(get("file")?),
        since: get("since").and_then(|v| v.parse().ok()),
        bytes: get("bytes").and_then(|v| v.parse().ok()),
        copy,
        at,
    })
}

fn mtime_secs(p: &Path) -> Option<i64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(d.as_secs()).ok()
}

/// Every note under `dir` whose session file is still behind, by name.
/// Best-effort: what cannot be read is skipped.
pub(crate) fn still_behind(dir: &Path) -> Vec<Note> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Note> = rd
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_name()?.to_str()?.strip_suffix(".note")?;
            let copy = Some(dir.join(format!("{name}.jsonl"))).filter(|p| p.is_file());
            let text = std::fs::read_to_string(&path).ok()?;
            parse_note(name, &text, copy, mtime_secs(&path)?)
        })
        .filter(is_behind)
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The hook wrote its note at one moment; the agent may have saved the session
/// after it, on its way out for one. So the files are asked again.
fn is_behind(n: &Note) -> bool {
    if let Some(copy) = &n.copy {
        let Some(id) = last_entry_id(copy) else {
            return false;
        };
        let key = format!("\"id\":\"{id}\"");
        return !n.file.exists() || !tail_text(&n.file, TAIL_MAX).contains(&key);
    }
    match n.bytes {
        Some(b) => std::fs::metadata(&n.file).is_ok_and(|m| m.len() == b),
        None => mtime_secs(&n.file).is_none_or(|m| m <= n.at),
    }
}

/// The end of `p`, at most `max` bytes; empty when it cannot be read.
fn tail_text(p: &Path, max: u64) -> String {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(p)?;
        let from = f.metadata()?.len().saturating_sub(max);
        f.seek(SeekFrom::Start(from))?;
        let mut buf = Vec::new();
        f.take(max).read_to_end(&mut buf)?;
        Ok(buf)
    };
    read()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

fn last_entry_id(p: &Path) -> Option<String> {
    let text = tail_text(p, TAIL_MAX);
    let line = text.lines().rfind(|l| !l.trim().is_empty())?;
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    v["id"].as_str().map(str::to_string)
}

/// Unix second of the last entry of the session file `p` that says when it was
/// written.
pub(crate) fn last_entry_at(p: &Path) -> Option<i64> {
    // One entry with a picture can be longer than the first look.
    [TAIL_FIRST, TAIL_MAX].into_iter().find_map(|max| {
        tail_text(p, max).lines().rev().find_map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).ok()?;
            parse_iso_utc(v["timestamp"].as_str()?)
        })
    })
}

/// Of the copies under `dir` of session `id`, the current one and those earlier
/// runs left, the one that goes furthest, with the time of its last entry.
pub(crate) fn newest_copy(dir: &Path, id: &str) -> Option<(i64, PathBuf)> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let run = path
                .file_name()?
                .to_str()?
                .strip_prefix(id)?
                .strip_suffix(".jsonl")?;
            let ours = run.is_empty()
                || run
                    .strip_prefix('.')
                    .is_some_and(|ms| !ms.is_empty() && ms.bytes().all(|b| b.is_ascii_digit()));
            if !ours {
                return None;
            }
            Some((last_entry_at(&path)?, path))
        })
        .max()
}

/// `kb sessions recover <id> --saved-copy [--out FILE]`: the copy kb keeps of a
/// session omp stopped saving, byte for byte, as a file omp can open. Reads
/// this host's cache dir only, no daemon. A file that exists is never replaced:
/// it could be the agent's own.
pub fn recover(id: &str, out: Option<&Path>) -> Result<()> {
    let dir = unsaved_dir().context("no cache dir: neither XDG_CACHE_HOME nor HOME is set")?;
    recover_from(&dir, id, out)
}

fn recover_from(dir: &Path, id: &str, out: Option<&Path>) -> Result<()> {
    let plain = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    let src = dir.join(format!("{id}.jsonl"));
    if !plain || !src.is_file() {
        bail!(
            "kb holds no saved copy of session {id} on this machine (`kb doctor --hooks` lists \
             the ones it has; `kb sessions recover {id}` prints the captured transcript)"
        );
    }
    let mut from =
        std::fs::File::open(&src).with_context(|| format!("reading {}", src.display()))?;
    let Some(path) = out else {
        std::io::copy(&mut from, &mut std::io::stdout().lock())?;
        return Ok(());
    };
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("creating {} (it must not exist yet)", path.display()))?;
    std::io::copy(&mut from, &mut to).with_context(|| format!("writing {}", path.display()))?;
    eprintln!(
        "wrote {}. Quit the omp that has this session open, then run: omp --resume {}",
        path.display(),
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "{\"type\":\"session\",\"id\":\"s-1\"}\n";
    const A: &str = "{\"type\":\"message\",\"id\":\"aaaaaaaa\"}\n";
    const B: &str = "{\"type\":\"message\",\"id\":\"bbbbbbbb\"}\n";

    fn note(dir: &Path, name: &str, body: &str) {
        std::fs::write(dir.join(format!("{name}.note")), body).unwrap();
    }

    #[test]
    fn a_session_is_listed_only_while_its_file_lacks_the_end_of_the_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let own = tmp.path().join("own.jsonl");
        std::fs::write(&own, format!("{HEAD}{A}")).unwrap();
        std::fs::write(tmp.path().join("s-1.jsonl"), format!("{HEAD}{A}{B}")).unwrap();
        note(
            tmp.path(),
            "s-1",
            &format!(
                "harness=omp\nsession_id=s-1\nfile={}\nsince=1800000000\ncopy=1\n",
                own.display()
            ),
        );
        let got = still_behind(tmp.path());
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].name.as_str(), got[0].since, got[0].copy.is_some()),
            ("s-1", Some(1_800_000_000), true)
        );
        // omp wrote the rest after the note was made
        std::fs::write(&own, format!("{HEAD}{A}{B}")).unwrap();
        assert!(still_behind(tmp.path()).is_empty());
        // a file that is gone holds nothing
        std::fs::remove_file(&own).unwrap();
        assert_eq!(still_behind(tmp.path()).len(), 1);
    }

    #[test]
    fn a_transcript_that_grew_again_is_not_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let own = tmp.path().join("t.jsonl");
        std::fs::write(&own, "12345").unwrap();
        note(
            tmp.path(),
            "c-1",
            &format!(
                "harness=claude\nfile={}\nsince=1800000000\nbytes=5\ncopy=0\n",
                own.display()
            ),
        );
        let got = still_behind(tmp.path());
        assert_eq!((got.len(), got[0].copy.is_none()), (1, true));
        std::fs::write(&own, "123456").unwrap();
        assert!(still_behind(tmp.path()).is_empty());
        // half a note, and no directory at all, list nothing
        note(tmp.path(), "c-1", "harness=claude\n");
        assert!(still_behind(tmp.path()).is_empty());
        assert!(still_behind(&tmp.path().join("none")).is_empty());
    }

    #[test]
    fn the_copy_that_goes_furthest_is_found_among_those_of_the_session() {
        let tmp = tempfile::tempdir().unwrap();
        let entry = |time: &str| format!("{{\"id\":\"a\",\"timestamp\":\"2026-12-{time}Z\"}}\n");
        let put = |name: &str, body: String| {
            let p = tmp.path().join(name);
            std::fs::write(&p, body).unwrap();
            p
        };
        assert_eq!(newest_copy(tmp.path(), "s-1"), None);
        put("s-1.jsonl", format!("{HEAD}{}", entry("21T10:00:00.000")));
        // Its last entry has no time, and is longer than the first look.
        let long = "x".repeat(TAIL_FIRST as usize);
        let left = put(
            "s-1.1800000000000.jsonl",
            format!(
                "{HEAD}{}{{\"id\":\"b\",\"data\":\"{long}\"}}\n",
                entry("22T10:00:00.000")
            ),
        );
        for other in ["s-10.jsonl", "s-1.x.jsonl", "s-1.note", "s-1.jsonl.9.tmp"] {
            put(other, entry("23T10:00:00.000"));
        }
        assert_eq!(
            newest_copy(tmp.path(), "s-1"),
            Some((parse_iso_utc("2026-12-22T10:00:00Z").unwrap(), left))
        );
        assert_eq!(newest_copy(&tmp.path().join("none"), "s-1"), None);
    }

    #[test]
    fn the_copy_is_written_out_unchanged_and_never_over_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let body = format!("{HEAD}{A}{B}");
        std::fs::write(tmp.path().join("s-1.jsonl"), &body).unwrap();
        let out = tmp.path().join("out.jsonl");
        recover_from(tmp.path(), "s-1", Some(&out)).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), body);
        std::fs::write(&out, "mine").unwrap();
        assert!(recover_from(tmp.path(), "s-1", Some(&out)).is_err());
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "mine");
        for bad in ["s-2", "../s-1", ""] {
            assert!(recover_from(tmp.path(), bad, None).is_err(), "{bad:?}");
        }
    }
}
