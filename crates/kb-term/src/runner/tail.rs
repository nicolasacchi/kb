//! `fs_tail` (TAILCORE): read the in-progress transcript of a harness session
//! on the host, for the daemon's live Conversation tail.
//!
//! kb-server runs in a container that cannot see the host's harness
//! folders, so the runner reads the transcript here and answers its complete
//! lines, untranslated. Claude and omp are served (OMPTAIL). The path is
//! never taken from the client:
//!
//! * claude: `<claude root>/projects/<slug(cwd)>/<session_id>.jsonl`, found
//!   by an exact probe and then a bounded one-level glob;
//! * omp: `<omp root>/sessions/<bucket(cwd)>/<timestamp>_<session_id>.jsonl`,
//!   found by listing the bucket for the last-sorting such name and then a
//!   bounded scan of the other buckets.
//!
//! EVERY open (and the omp bucket listing) goes through the same
//! `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_SYMLINKS)`
//! machinery as the file routes, beneath the harness's transcript folder. A
//! `..` in a cwd cannot climb (the slug keeps ASCII alphanumerics only, the
//! bucket name has no separator), a symlinked folder or transcript is
//! refused by the kernel, and the session id is a plain token. Once the file
//! is open the read is one code path for both harnesses.
//!
//! **Bounded.** A backward window (no `from`) is at most 16 MiB of source
//! bytes; a delta is at most 512 KiB (extended up to 4 MiB only to finish ONE
//! long line). Whatever is read is then fitted to the reply budget AFTER JSON
//! escaping (the relay refuses a reply line over 17 MiB), dropping the oldest
//! lines of a window and the newest of a delta, so an escape-heavy transcript
//! can never produce an unreadable reply.
//!
//! **Files beside the transcript (AGENTS).** With `side` the same request reads
//! one agent's transcript, a workflow run's journal or its result file. The
//! transcript is found first, exactly as above, and the path is then built from
//! its own folder and the checked names (`runner::agents`), so a side file can
//! only be one of that session.
//!
//! **No content in logs or errors.** The runner never inspects, logs or
//! echoes a line: every error string here is a fixed phrase.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::runner::RunnerError;
use crate::wire::{FsSide, FsTailData, Harness};

/// Largest backward window, in source bytes.
pub const BACK_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Largest delta, in source bytes (the daemon's live-delta budget).
pub const DELTA_MAX_BYTES: u64 = 512 * 1024;
/// How far a delta may reach to finish a single line longer than the delta
/// budget before that line is dropped as a fragment.
const LONG_LINE_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The reply budget for `lines` AFTER JSON escaping (the relay's reply line
/// limit is 17 MiB; the envelope and the other fields are a few hundred
/// bytes).
pub const REPLY_BUDGET_BYTES: usize = 16 * 1024 * 1024;
/// Bound on the one-level glob over the transcript folder (Claude's project
/// folders, omp's buckets).
const GLOB_CAP: usize = 4096;

/// One `fs_tail` request, unpacked.
#[derive(Debug, Clone)]
pub struct TailArgs {
    pub session_id: String,
    pub cwd: String,
    pub from: Option<u64>,
    pub inode: Option<u64>,
    pub max_bytes: Option<u64>,
    /// One file beside the transcript instead of the transcript (AGENTS).
    pub side: Option<FsSide>,
}

/// A transcript that was found: the opened harness folder, the transcript's
/// path beneath it, and the transcript itself.
#[cfg(target_os = "linux")]
pub(crate) struct Located {
    pub root: std::os::fd::OwnedFd,
    pub rel: PathBuf,
    pub fd: std::os::fd::OwnedFd,
}

/// Only Claude and omp transcripts are served (OMPTAIL).
pub fn require_served(harness: Harness) -> Result<(), RunnerError> {
    if matches!(harness, Harness::Claude | Harness::Omp) {
        Ok(())
    } else {
        Err(RunnerError::BadRequest(
            "fs_tail serves claude and omp sessions only".to_string(),
        ))
    }
}

/// The host's Claude `projects` folder: `$CLAUDE_CONFIG_DIR/projects`, else
/// `$HOME/.claude/projects`.
pub fn projects_root() -> Option<PathBuf> {
    let base = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => PathBuf::from(std::env::var_os("HOME").filter(|v| !v.is_empty())?).join(".claude"),
    };
    Some(base.join("projects"))
}

/// Claude's project folder name for a working directory: every character
/// that is not an ASCII alphanumeric becomes `-` (no squeezing). Pinned
/// against kb-core's `claude_project_slug`, which this crate cannot import.
pub fn project_slug(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// A non-empty environment value.
fn env_dir(key: &str) -> Option<OsString> {
    std::env::var_os(key).filter(|v| !v.is_empty())
}

/// OMPTAIL: omp's agent folder from its three inputs (each ignored when
/// empty): `<agent_dir>`, else `<home>/<config_dir or .omp>/agent`. Its
/// `sessions` folder holds the transcripts; its `terminal-sessions` folder
/// holds the per-terminal records OMPATTEST reads.
fn omp_agent_dir_from(
    agent_dir: Option<OsString>,
    config_dir: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    let set = |v: Option<OsString>| v.filter(|v| !v.is_empty());
    Some(match set(agent_dir) {
        Some(v) => PathBuf::from(v),
        None => {
            let config = set(config_dir).unwrap_or_else(|| OsString::from(".omp"));
            PathBuf::from(set(home)?).join(config).join("agent")
        }
    })
}

/// OMPTAIL: omp's `sessions` folder: `<agent folder>/sessions`.
fn omp_sessions_root_from(
    agent_dir: Option<OsString>,
    config_dir: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    Some(omp_agent_dir_from(agent_dir, config_dir, home)?.join("sessions"))
}

/// OMPATTEST: the host's omp agent folder: `$PI_CODING_AGENT_DIR`, else
/// `$HOME/<$PI_CONFIG_DIR or .omp>/agent`. The one place that rule lives; the
/// transcript root above is derived from it.
pub fn omp_agent_dir() -> Option<PathBuf> {
    omp_agent_dir_from(
        env_dir("PI_CODING_AGENT_DIR"),
        env_dir("PI_CONFIG_DIR"),
        env_dir("HOME"),
    )
}

/// OMPTAIL: the host's omp `sessions` folder (one bucket folder per working
/// directory): `$PI_CODING_AGENT_DIR/sessions`, else
/// `$HOME/<$PI_CONFIG_DIR or .omp>/agent/sessions`.
pub fn omp_sessions_root() -> Option<PathBuf> {
    omp_sessions_root_from(
        env_dir("PI_CODING_AGENT_DIR"),
        env_dir("PI_CONFIG_DIR"),
        env_dir("HOME"),
    )
}

/// OMPTAIL: the home and temp roots omp's bucket rule compares a cwd
/// against, as this process has them (the runner runs as the harness's
/// user): `$HOME` (empty when unset), and `$TMPDIR`, `$TMP`, `$TEMP`, else
/// `/tmp`.
fn omp_bucket_roots() -> (String, String) {
    let lossy = |v: OsString| v.to_string_lossy().into_owned();
    let home = env_dir("HOME").map(lossy).unwrap_or_default();
    let tmp = ["TMPDIR", "TMP", "TEMP"]
        .into_iter()
        .find_map(env_dir)
        .map(lossy)
        .unwrap_or_else(|| "/tmp".to_string());
    (home, tmp)
}

/// OMPTAIL: omp's bucket folder name for a working directory. A duplicate
/// that MUST stay in step with omp's own `getDefaultSessionDirName`
/// (`session-paths.ts`, the writer of these folders) and with kb-core's
/// `omp_bucket_name` (`sessions/handoff/omp.rs`), which this crate cannot
/// import:
///
/// * under `tmp` (checked first): `-tmp-<relative>` (`tmp` itself: `-tmp`);
/// * under `home`: `-<relative>` (`home` itself: `-`);
/// * else `--<absolute path without the leading slash>--`;
///
/// with `/`, `\` and `:` replaced by `-`. A relative part that starts with
/// `..` counts as outside, as omp's own check has it. The name never holds
/// a separator, so it is always ONE path component.
pub fn omp_bucket_name(cwd: &str, home: &str, tmp: &str) -> String {
    fn within<'a>(path: &'a str, base: &str) -> Option<&'a str> {
        let base = base.trim_end_matches('/');
        if base.is_empty() {
            return None;
        }
        if path == base {
            return Some("");
        }
        path.strip_prefix(base)?
            .strip_prefix('/')
            .filter(|rel| !rel.starts_with(".."))
    }
    fn encode(part: &str) -> String {
        part.replace(['/', '\\', ':'], "-")
    }
    let cwd = cwd.trim_end_matches('/');
    if let Some(rel) = within(cwd, tmp) {
        return if rel.is_empty() {
            "-tmp".to_string()
        } else {
            format!("-tmp-{}", encode(rel))
        };
    }
    if let Some(rel) = within(cwd, home) {
        return format!("-{}", encode(rel));
    }
    format!("--{}--", encode(cwd.strip_prefix('/').unwrap_or(cwd)))
}

/// A plain session-id token: non-empty, at most 128 bytes, ASCII
/// alphanumerics, `-` and `_`. Rejects every separator and every dot, so an
/// id can never name a path.
pub fn valid_session_id(sid: &str) -> bool {
    !sid.is_empty()
        && sid.len() <= 128
        && sid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Escaped size of one line as it will sit inside the reply's JSON string
/// (without the surrounding quotes).
pub(crate) fn escaped_len(line: &[u8]) -> usize {
    let s = String::from_utf8_lossy(line);
    serde_json::to_string(&*s)
        .map(|j| j.len().saturating_sub(2))
        .unwrap_or(usize::MAX / 2)
}

/// Pick the whole lines of `chunk` (complete, newline-terminated) that fit
/// `budget` after escaping: `keep_newest` keeps a suffix (a window drops its
/// OLDEST lines), otherwise a prefix (a delta drops its NEWEST). Returns the
/// kept byte range.
fn fit(chunk: &[u8], keep_newest: bool, budget: usize) -> (usize, usize) {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut s = 0usize;
    for (i, b) in chunk.iter().enumerate() {
        if *b == b'\n' {
            ranges.push((s, i + 1));
            s = i + 1;
        }
    }
    let mut used = 0usize;
    if keep_newest {
        let mut lo = chunk.len();
        for (a, b) in ranges.iter().rev() {
            used = used.saturating_add(escaped_len(&chunk[*a..*b]));
            if used > budget {
                break;
            }
            lo = *a;
        }
        (lo, chunk.len())
    } else {
        let mut hi = 0usize;
        for (a, b) in &ranges {
            used = used.saturating_add(escaped_len(&chunk[*a..*b]));
            if used > budget {
                break;
            }
            hi = *b;
        }
        (0, hi)
    }
}

/// Read `fs_tail` for `args` beneath `projects` with the production reply
/// budget.
pub fn fs_tail(projects: &Path, args: &TailArgs) -> Result<FsTailData, RunnerError> {
    fs_tail_with(projects, args, REPLY_BUDGET_BYTES)
}

/// OMPTAIL: read `fs_tail` for an omp session beneath omp's `sessions`
/// folder, with this process's home and temp roots for the bucket rule and
/// the production reply budget and glob cap.
pub fn fs_tail_omp(sessions: &Path, args: &TailArgs) -> Result<FsTailData, RunnerError> {
    let (home, tmp) = omp_bucket_roots();
    fs_tail_omp_with(sessions, &home, &tmp, args, REPLY_BUDGET_BYTES, GLOB_CAP)
}

#[cfg(target_os = "linux")]
pub fn fs_tail_with(
    projects: &Path,
    args: &TailArgs,
    budget: usize,
) -> Result<FsTailData, RunnerError> {
    let found = locate_claude(projects, &args.session_id, &args.cwd)?;
    read_located(found, false, args, budget)
}

/// Read what `args` asks for once the session's transcript is found: the
/// transcript, or one file beside it.
#[cfg(target_os = "linux")]
fn read_located(
    found: Located,
    omp: bool,
    args: &TailArgs,
    budget: usize,
) -> Result<FsTailData, RunnerError> {
    use std::os::fd::AsRawFd;

    use crate::runner::agents::{read_run_file, side_path};
    use crate::runner::files::sys::open_beneath;

    let Some(side) = &args.side else {
        return read_transcript(found.fd, args, budget);
    };
    let rel = side_path(&found.rel, side, omp)?;
    let fd = open_beneath(found.root.as_raw_fd(), &rel)?;
    if matches!(side, FsSide::Run { .. }) {
        read_run_file(fd)
    } else {
        read_transcript(fd, args, budget)
    }
}

/// Find a Claude session's transcript beneath `projects`.
#[cfg(target_os = "linux")]
pub(crate) fn locate_claude(
    projects: &Path,
    session_id: &str,
    cwd: &str,
) -> Result<Located, RunnerError> {
    use std::os::fd::AsRawFd;

    use crate::runner::files::sys::{open_beneath, open_root};

    if !valid_session_id(session_id) {
        return Err(RunnerError::BadRequest(
            "session_id is not a plain token".to_string(),
        ));
    }
    let rootfd = open_root(projects)
        .map_err(|_| RunnerError::NotFound("no transcript folder on this host".to_string()))?;
    let file_name = format!("{session_id}.jsonl");

    // Exact probe: <slug(cwd)>/<sid>.jsonl.
    let mut found = None;
    if !cwd.is_empty() {
        let rel = Path::new(&project_slug(cwd)).join(&file_name);
        match open_beneath(rootfd.as_raw_fd(), &rel) {
            Ok(fd) => found = Some((rel, fd)),
            Err(RunnerError::NotFound(_)) => {}
            // A refusal (a symlink, an escape) is an answer, never a reason
            // to go looking elsewhere.
            Err(e) => return Err(e),
        }
    }
    // Bounded one-level glob: <any project>/<sid>.jsonl. A candidate the
    // kernel refuses (a symlinked folder) is skipped.
    if found.is_none() {
        let entries = std::fs::read_dir(projects)
            .map_err(|_| RunnerError::NotFound("no transcript folder on this host".to_string()))?;
        for entry in entries.flatten().take(GLOB_CAP) {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if name.is_empty() || name.contains('/') || name == "." || name == ".." {
                continue;
            }
            let rel = Path::new(&name).join(&file_name);
            if let Ok(fd) = open_beneath(rootfd.as_raw_fd(), &rel) {
                found = Some((rel, fd));
                break;
            }
        }
    }
    let (rel, fd) =
        found.ok_or_else(|| RunnerError::NotFound("no transcript for that session".to_string()))?;
    Ok(Located {
        root: rootfd,
        rel,
        fd,
    })
}

/// The read once the transcript is open, shared by every served harness:
/// the regular-file check, then a delta (`from` + `inode`) or a backward
/// window, fitted to `budget`.
#[cfg(target_os = "linux")]
fn read_transcript(
    fd: std::os::fd::OwnedFd,
    args: &TailArgs,
    budget: usize,
) -> Result<FsTailData, RunnerError> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::FileExt;

    use crate::runner::files::sys::{fstat, kind};

    let st = fstat(fd.as_raw_fd())?;
    if kind(&st) != libc::S_IFREG {
        return Err(RunnerError::NotAFile("not a regular file".to_string()));
    }
    let size = st.st_size.max(0) as u64;
    let inode = st.st_ino;
    let file = std::fs::File::from(fd);

    let read_range = |from: u64, to: u64| -> Result<Vec<u8>, RunnerError> {
        let want = to.saturating_sub(from) as usize;
        let mut buf = vec![0u8; want];
        let mut got = 0usize;
        while got < want {
            match file.read_at(&mut buf[got..], from + got as u64) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(RunnerError::Io("read failed".to_string())),
            }
        }
        // A file that shrank under the read serves what existed.
        buf.truncate(got);
        Ok(buf)
    };

    // A delta only counts while the offset AND the inode still describe this
    // file; anything else is a restart the caller must act on.
    let delta_from = match (args.from, args.inode) {
        (Some(off), Some(ino)) if off <= size && ino == inode => Some(off),
        _ => None,
    };
    let truncated_restart = args.from.is_some() && delta_from.is_none();

    if let Some(off) = delta_from {
        let remaining = size - off;
        let mut fragment_dropped = false;
        let mut scan = remaining.min(DELTA_MAX_BYTES);
        let mut buf = read_range(off, off + scan)?;
        let mut nl = buf.iter().rposition(|&b| b == b'\n');
        if nl.is_none() && remaining > scan {
            // One line longer than the delta budget: reach for its end.
            scan = remaining.min(LONG_LINE_MAX_BYTES);
            buf = read_range(off, off + scan)?;
            nl = buf.iter().rposition(|&b| b == b'\n');
            if nl.is_none() && remaining > LONG_LINE_MAX_BYTES {
                // Past the guard with no newline in sight: drop the fragment.
                fragment_dropped = true;
            }
        }
        let (complete, mut next) = match nl {
            Some(p) => (&buf[..=p], off + p as u64 + 1),
            None if fragment_dropped => (&buf[..0], off + scan),
            // A partial trailing line: wait for the writer.
            None => (&buf[..0], off),
        };
        let (lo, hi) = fit(complete, false, budget);
        if hi < complete.len() {
            // Whole lines past the budget wait for the next poll, except a
            // single line that can never fit, which is dropped (counted).
            if hi == 0 && !complete.is_empty() {
                let first_end = complete
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(complete.len(), |p| p + 1);
                fragment_dropped = true;
                next = off + first_end as u64;
                return Ok(FsTailData {
                    inode,
                    size,
                    start_offset: off,
                    next_offset: next,
                    truncated_restart,
                    fragment_dropped,
                    lines: String::new(),
                });
            }
            next = off + hi as u64;
        }
        let lines = String::from_utf8_lossy(&complete[lo..hi]).into_owned();
        return Ok(FsTailData {
            inode,
            size,
            start_offset: off,
            next_offset: next,
            truncated_restart,
            fragment_dropped,
            lines,
        });
    }

    // Backward window.
    let max = args
        .max_bytes
        .unwrap_or(BACK_MAX_BYTES)
        .clamp(1, BACK_MAX_BYTES);
    let start = size.saturating_sub(max);
    let read_from = start.saturating_sub(1);
    let buf = read_range(read_from, size)?;
    let lead = (start - read_from) as usize;
    let body = buf.get(lead..).unwrap_or(&[]);
    // One byte in front tells whether `start` is already on a line boundary.
    let on_boundary = start == 0 || buf.first() == Some(&b'\n');
    let skip = if on_boundary {
        0
    } else {
        match body.iter().position(|&b| b == b'\n') {
            Some(p) => p + 1,
            None => body.len(),
        }
    };
    let slice = &body[skip.min(body.len())..];
    let end = slice.iter().rposition(|&b| b == b'\n').map_or(0, |p| p + 1);
    let complete = &slice[..end];
    let (lo, hi) = fit(complete, true, budget);
    let begin = start + skip as u64 + lo as u64;
    let next_offset = if end == 0 && skip >= body.len() {
        size
    } else {
        start + skip as u64 + end as u64
    };
    Ok(FsTailData {
        inode,
        size,
        start_offset: begin,
        next_offset,
        truncated_restart,
        fragment_dropped: false,
        lines: String::from_utf8_lossy(&complete[lo..hi]).into_owned(),
    })
}

/// OMPTAIL: the last-sorting name in `<root>/<bucket>` that ends with
/// `suffix` (omp prefixes a file-safe ISO timestamp, so name order is time
/// order). The bucket is opened and listed by the file routes' contained
/// `ls`, whose name filter doubles as the collector here: every name is
/// "skipped", so nothing is stat'ed or returned.
#[cfg(target_os = "linux")]
fn newest_match(root: &Path, bucket: &str, suffix: &str) -> Result<Option<String>, RunnerError> {
    let best = std::cell::RefCell::new(String::new());
    let collect = |name: &str| {
        let newer = name.ends_with(suffix) && name > best.borrow().as_str();
        if newer {
            *best.borrow_mut() = name.to_string();
        }
        true
    };
    crate::runner::files::sys::ls(root, Path::new(bucket), &collect)?;
    let best = best.into_inner();
    Ok((!best.is_empty()).then_some(best))
}

/// OMPTAIL: a directory of this process's own environment in its canonical
/// spelling, as omp compares it; one that does not resolve is kept as is.
#[cfg(target_os = "linux")]
fn canonical_dir(dir: &str) -> String {
    if dir.is_empty() {
        return String::new();
    }
    std::fs::canonicalize(dir)
        .ok()
        .and_then(|p| p.to_str().map(str::to_string))
        .unwrap_or_else(|| dir.to_string())
}

/// OMPTAIL: [`fs_tail_omp`] with the bucket rule's roots, the reply budget
/// and the glob cap chosen by the caller. The file is
/// `<bucket(cwd)>/<timestamp>_<session_id>.jsonl` beneath `sessions`; the
/// read itself is the Claude path's.
#[cfg(target_os = "linux")]
pub fn fs_tail_omp_with(
    sessions: &Path,
    home: &str,
    tmp: &str,
    args: &TailArgs,
    budget: usize,
    glob_cap: usize,
) -> Result<FsTailData, RunnerError> {
    let found = locate_omp(sessions, home, tmp, &args.session_id, &args.cwd, glob_cap)?;
    read_located(found, true, args, budget)
}

/// AGENTS: [`locate_omp`] with this process's own roots and the glob cap.
#[cfg(target_os = "linux")]
pub(crate) fn locate_omp_here(
    sessions: &Path,
    session_id: &str,
    cwd: &str,
) -> Result<Located, RunnerError> {
    let (home, tmp) = omp_bucket_roots();
    locate_omp(sessions, &home, &tmp, session_id, cwd, GLOB_CAP)
}

/// OMPTAIL: find an omp session's transcript beneath `sessions`.
#[cfg(target_os = "linux")]
fn locate_omp(
    sessions: &Path,
    home: &str,
    tmp: &str,
    session_id: &str,
    cwd: &str,
    glob_cap: usize,
) -> Result<Located, RunnerError> {
    use std::os::fd::AsRawFd;

    use crate::runner::files::sys::{open_beneath, open_root};

    if !valid_session_id(session_id) {
        return Err(RunnerError::BadRequest(
            "session_id is not a plain token".to_string(),
        ));
    }
    let rootfd = open_root(sessions)
        .map_err(|_| RunnerError::NotFound("no transcript folder on this host".to_string()))?;
    let suffix = format!("_{session_id}.jsonl");

    // The cwd's own bucket: the newest `<anything>_<sid>.jsonl` in it. The
    // cwd only ever becomes a name here (it is never resolved on disk), so
    // a cwd omp saw through another spelling is left to the scan below.
    let mut found = None;
    if !cwd.is_empty() {
        let bucket = omp_bucket_name(cwd, &canonical_dir(home), &canonical_dir(tmp));
        let newest = match newest_match(sessions, &bucket, &suffix) {
            Ok(name) => name,
            Err(RunnerError::NotFound(_)) => None,
            // A refusal (a symlinked bucket) is an answer, never a reason
            // to go looking elsewhere.
            Err(e) => return Err(e),
        };
        if let Some(name) = newest {
            let rel = Path::new(&bucket).join(name);
            match open_beneath(rootfd.as_raw_fd(), &rel) {
                Ok(fd) => found = Some((rel, fd)),
                Err(RunnerError::NotFound(_)) => {}
                // The same for the transcript itself.
                Err(e) => return Err(e),
            }
        }
    }
    // Bounded one-level scan: <any bucket>/<anything>_<sid>.jsonl. A bucket
    // or a candidate the kernel refuses (a symlink) is skipped.
    if found.is_none() {
        let entries = std::fs::read_dir(sessions)
            .map_err(|_| RunnerError::NotFound("no transcript folder on this host".to_string()))?;
        for entry in entries.flatten().take(glob_cap) {
            let Some(bucket) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if bucket.is_empty() || bucket.contains('/') || bucket == "." || bucket == ".." {
                continue;
            }
            let Ok(Some(name)) = newest_match(sessions, &bucket, &suffix) else {
                continue;
            };
            let rel = Path::new(&bucket).join(name);
            if let Ok(fd) = open_beneath(rootfd.as_raw_fd(), &rel) {
                found = Some((rel, fd));
                break;
            }
        }
    }
    let (rel, fd) =
        found.ok_or_else(|| RunnerError::NotFound("no transcript for that session".to_string()))?;
    Ok(Located {
        root: rootfd,
        rel,
        fd,
    })
}

#[cfg(not(target_os = "linux"))]
pub fn fs_tail_with(
    _projects: &Path,
    _args: &TailArgs,
    _budget: usize,
) -> Result<FsTailData, RunnerError> {
    Err(RunnerError::Internal(
        "openat2 is unavailable on this platform; file access is refused".to_string(),
    ))
}

#[cfg(not(target_os = "linux"))]
pub fn fs_tail_omp_with(
    _sessions: &Path,
    _home: &str,
    _tmp: &str,
    _args: &TailArgs,
    _budget: usize,
    _glob_cap: usize,
) -> Result<FsTailData, RunnerError> {
    Err(RunnerError::Internal(
        "openat2 is unavailable on this platform; file access is refused".to_string(),
    ))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::Write;

    const SID: &str = "0a1b2c3d-0000-4000-8000-000000000000";

    fn args(cwd: &str) -> TailArgs {
        TailArgs {
            session_id: SID.to_string(),
            cwd: cwd.to_string(),
            from: None,
            inode: None,
            max_bytes: None,
            side: None,
        }
    }

    fn line(i: usize) -> String {
        format!("{{\"n\":{i:04}}}\n")
    }

    fn lines_of(n: usize) -> String {
        (0..n).map(line).collect()
    }

    /// `<root>/projects/<slug>/<sid>.jsonl` with `body`; returns (root, file).
    fn setup(cwd: &str, body: &str) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("projects").join(project_slug(cwd));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{SID}.jsonl"));
        std::fs::write(&file, body).unwrap();
        (tmp, file)
    }

    #[test]
    fn the_slug_matches_claudes_folder_naming() {
        assert_eq!(project_slug("/work/proj"), "-work-proj");
        assert_eq!(project_slug("/a.b_c/d e"), "-a-b-c-d-e");
        assert_eq!(project_slug("/../.."), "------");
        // Non-ASCII alphanumerics are replaced one char at a time.
        assert_eq!(project_slug("/é"), "--");
    }

    #[test]
    fn a_session_id_is_a_plain_token() {
        for ok in [SID, "abc_DEF-123", "a"] {
            assert!(valid_session_id(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "..",
            "../x",
            "a/b",
            "/abs",
            "a.jsonl",
            "a b",
            "a\0b",
            &"x".repeat(129),
        ] {
            assert!(!valid_session_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn claude_and_omp_are_served_and_no_other_harness() {
        assert!(require_served(Harness::Claude).is_ok());
        assert!(require_served(Harness::Omp).is_ok());
        for h in [Harness::Codex, Harness::Opencode, Harness::Grok] {
            let e = require_served(h).unwrap_err();
            assert_eq!(e.code(), "bad-request");
            let shown = e.message();
            assert!(shown.contains("claude") && shown.contains("omp"));
        }
    }

    #[test]
    fn a_backward_window_over_a_small_file_is_the_whole_file() {
        let body = lines_of(5);
        let (tmp, _) = setup("/work/proj", &body);
        let d = fs_tail(&tmp.path().join("projects"), &args("/work/proj")).unwrap();
        assert_eq!(d.lines, body);
        assert_eq!((d.start_offset, d.next_offset, d.size), (0, 55, 55));
        assert!(!d.truncated_restart && !d.fragment_dropped);
        assert!(d.inode > 0);
    }

    #[test]
    fn a_window_drops_a_partial_first_line_and_a_partial_last_line() {
        let mut bytes = lines_of(20).into_bytes();
        bytes.extend_from_slice(b"{\"part");
        let (tmp, _) = setup("/w", std::str::from_utf8(&bytes).unwrap());
        let mut a = args("/w");
        a.max_bytes = Some(11 * 3 + 6 + 5);
        let d = fs_tail(&tmp.path().join("projects"), &a).unwrap();
        assert_eq!(d.lines.lines().count(), 3, "{:?}", d.lines);
        assert!(d
            .lines
            .lines()
            .all(|l| l.starts_with("{\"n\"") && l.ends_with('}')));
        assert_eq!(d.next_offset, 220, "resumes at the unterminated line");
        assert_eq!(d.start_offset, 187);
        assert_eq!(
            &bytes[d.start_offset as usize..d.next_offset as usize],
            d.lines.as_bytes()
        );
    }

    #[test]
    fn a_window_starting_on_a_line_boundary_keeps_its_first_line() {
        let (tmp, _) = setup("/w", &lines_of(10));
        let mut a = args("/w");
        a.max_bytes = Some(44);
        let d = fs_tail(&tmp.path().join("projects"), &a).unwrap();
        assert_eq!(d.lines.lines().count(), 4);
        assert_eq!(d.start_offset, 66);
    }

    #[test]
    fn the_window_is_clamped_to_16_mib() {
        let (tmp, _) = setup("/w", &lines_of(3));
        let mut a = args("/w");
        a.max_bytes = Some(u64::MAX);
        assert_eq!(
            fs_tail(&tmp.path().join("projects"), &a).unwrap().lines,
            lines_of(3)
        );
        a.max_bytes = Some(0);
        // Zero is raised to one byte: a window with no complete line.
        let d = fs_tail(&tmp.path().join("projects"), &a).unwrap();
        assert_eq!(d.lines, "");
    }

    #[test]
    fn a_delta_resumes_and_an_idle_poll_is_empty() {
        let (tmp, file) = setup("/w", &lines_of(3));
        let root = tmp.path().join("projects");
        let first = fs_tail(&root, &args("/w")).unwrap();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap();
        f.write_all(b"{\"n\":9998}\n{\"n\":9999}\n").unwrap();
        let mut a = args("/w");
        a.from = Some(first.next_offset);
        a.inode = Some(first.inode);
        let d = fs_tail(&root, &a).unwrap();
        assert_eq!(d.lines, "{\"n\":9998}\n{\"n\":9999}\n");
        assert_eq!(d.start_offset, first.next_offset);
        assert!(!d.truncated_restart);
        a.from = Some(d.next_offset);
        let idle = fs_tail(&root, &a).unwrap();
        assert_eq!(idle.lines, "");
        assert_eq!(idle.next_offset, d.next_offset);
        assert_eq!(idle.size, d.size);
    }

    #[test]
    fn a_partial_trailing_line_waits_for_the_writer() {
        let (tmp, file) = setup("/w", &lines_of(2));
        let root = tmp.path().join("projects");
        let first = fs_tail(&root, &args("/w")).unwrap();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap();
        f.write_all(b"{\"n\":77").unwrap();
        let mut a = args("/w");
        a.from = Some(first.next_offset);
        a.inode = Some(first.inode);
        let d = fs_tail(&root, &a).unwrap();
        assert_eq!((d.lines.as_str(), d.next_offset), ("", first.next_offset));
        f.write_all(b"7}\n").unwrap();
        let d = fs_tail(&root, &a).unwrap();
        assert_eq!(d.lines, "{\"n\":777}\n");
    }

    #[test]
    fn a_shrunk_or_replaced_file_is_a_restart_window() {
        let (tmp, file) = setup("/w", &lines_of(6));
        let root = tmp.path().join("projects");
        let first = fs_tail(&root, &args("/w")).unwrap();
        // Shrunk in place.
        std::fs::write(&file, lines_of(1)).unwrap();
        let mut a = args("/w");
        a.from = Some(first.next_offset);
        a.inode = Some(first.inode);
        let d = fs_tail(&root, &a).unwrap();
        assert!(d.truncated_restart, "size below the offset");
        assert_eq!(d.lines, lines_of(1));
        // Replaced by a LONGER file with another inode.
        let other = file.with_file_name("other.tmp");
        std::fs::write(&other, lines_of(20)).unwrap();
        std::fs::rename(&other, &file).unwrap();
        let mut a = args("/w");
        a.from = Some(11);
        a.inode = Some(d.inode);
        let r = fs_tail(&root, &a).unwrap();
        assert!(r.truncated_restart, "a changed inode is a rotation");
        assert_eq!(r.lines, lines_of(20));
        // A `from` with no inode cannot be trusted either.
        let mut a = args("/w");
        a.from = Some(11);
        assert!(fs_tail(&root, &a).unwrap().truncated_restart);
    }

    #[test]
    fn one_line_longer_than_the_delta_budget_is_still_returned_whole() {
        let big = format!("{{\"x\":\"{}\"}}\n", "a".repeat(700 * 1024));
        let (tmp, _) = setup("/w", &format!("{}{}", lines_of(1), big));
        let root = tmp.path().join("projects");
        let mut a = args("/w");
        a.from = Some(11);
        a.inode = Some(fs_tail(&root, &args("/w")).unwrap().inode);
        let d = fs_tail(&root, &a).unwrap();
        assert_eq!(d.lines, big);
        assert!(!d.fragment_dropped);
    }

    #[test]
    fn an_unterminated_line_past_the_guard_is_dropped_and_counted() {
        let junk = "z".repeat(5 * 1024 * 1024);
        let (tmp, _) = setup("/w", &format!("{}{}", lines_of(1), junk));
        let root = tmp.path().join("projects");
        let first = fs_tail(&root, &args("/w")).unwrap();
        let mut a = args("/w");
        a.from = Some(11);
        a.inode = Some(first.inode);
        let d = fs_tail(&root, &a).unwrap();
        assert_eq!(d.lines, "");
        assert!(d.fragment_dropped);
        assert!(d.next_offset > 11, "resynced past the fragment");
    }

    #[test]
    fn the_reply_budget_is_applied_after_escaping() {
        // Every line is quote-heavy, so its escaped form is ~2x its raw size.
        let body: String = (0..400)
            .map(|i| format!("{{\"q\":\"{}\"}}\n", "\\\"".repeat(100 + i % 7)))
            .collect();
        let (tmp, _) = setup("/w", &body);
        let root = tmp.path().join("projects");
        let d = fs_tail_with(&root, &args("/w"), 40_000).unwrap();
        assert!(!d.lines.is_empty());
        let wire = serde_json::to_string(&d.lines).unwrap().len() - 2;
        assert!(wire <= 40_000, "{wire}");
        assert!(d.lines.ends_with('\n'));
        assert!(body.ends_with(&d.lines), "a window keeps the NEWEST lines");
        assert!(d.start_offset > 0, "the oldest lines were dropped");
        assert_eq!(d.next_offset, body.len() as u64);

        // A delta keeps the OLDEST lines and leaves the rest for the next poll.
        let mut a = args("/w");
        a.from = Some(0);
        a.inode = Some(d.inode);
        let first = fs_tail_with(&root, &a, 40_000).unwrap();
        assert!(body.starts_with(&first.lines));
        assert!(first.next_offset < body.len() as u64);
        assert_eq!(first.next_offset as usize, first.lines.len());
    }

    #[test]
    fn a_missing_session_is_not_found_and_the_glob_finds_another_folder() {
        let (tmp, _) = setup("/work/proj", &lines_of(2));
        let root = tmp.path().join("projects");
        // Wrong cwd: the exact probe misses, the glob finds the file.
        assert_eq!(
            fs_tail(&root, &args("/elsewhere")).unwrap().lines,
            lines_of(2)
        );
        // No cwd at all: glob only.
        assert_eq!(fs_tail(&root, &args("")).unwrap().lines, lines_of(2));
        let mut a = args("/work/proj");
        a.session_id = "ffffffff-0000-4000-8000-000000000000".to_string();
        let e = fs_tail(&root, &a).unwrap_err();
        assert_eq!(e.code(), "not-found");
        // No projects folder at all.
        let e = fs_tail(&tmp.path().join("nope"), &args("/w")).unwrap_err();
        assert_eq!(e.code(), "not-found");
    }

    #[test]
    fn a_traversing_cwd_or_session_id_never_leaves_the_projects_folder() {
        let (tmp, _) = setup("/w", &lines_of(1));
        let root = tmp.path().join("projects");
        // A file OUTSIDE the projects folder that a `..` would reach.
        std::fs::write(tmp.path().join(format!("{SID}.jsonl")), "{\"outside\":1}\n").unwrap();
        for cwd in ["/..", "..", "../..", "/w/../..", "/../../etc"] {
            let r = fs_tail(&root, &args(cwd));
            // The slug has no separators, so the exact probe is a miss and
            // the glob still only looks beneath `projects`: the in-folder
            // file is found, the outside one never is.
            if let Ok(d) = r {
                assert!(!d.lines.contains("outside"), "{cwd}");
            }
        }
        for sid in ["../x", "..", "a/b", "/etc/passwd", ""] {
            let mut a = args("/w");
            a.session_id = sid.to_string();
            let e = fs_tail(&root, &a).unwrap_err();
            assert_eq!(e.code(), "bad-request", "{sid:?}");
        }
    }

    #[test]
    fn a_symlinked_folder_or_transcript_is_refused_and_never_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("projects");
        std::fs::create_dir_all(&root).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join(format!("{SID}.jsonl")), "{\"secretmark\":1}\n").unwrap();

        // The project folder is a symlink out of the root.
        std::os::unix::fs::symlink(&outside, root.join(project_slug("/w"))).unwrap();
        let e = fs_tail(&root, &args("/w")).unwrap_err();
        assert_ne!(e.code(), "ok");
        assert!(!format!("{e:?} {}", e.message()).contains("secretmark"));
        // The glob skips it too: no cwd means no exact probe.
        let e = fs_tail(&root, &args("")).unwrap_err();
        assert_eq!(e.code(), "not-found");

        // The transcript itself is a symlink.
        let dir = root.join(project_slug("/v"));
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(
            outside.join(format!("{SID}.jsonl")),
            dir.join(format!("{SID}.jsonl")),
        )
        .unwrap();
        let e = fs_tail(&root, &args("/v")).unwrap_err();
        assert!(!format!("{e:?} {}", e.message()).contains("secretmark"));
        assert_ne!(e.code(), "ok");
    }

    #[test]
    fn a_non_regular_file_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("projects");
        let dir = root.join(project_slug("/w"));
        std::fs::create_dir_all(dir.join(format!("{SID}.jsonl"))).unwrap();
        let e = fs_tail(&root, &args("/w")).unwrap_err();
        assert_eq!(e.code(), "not-a-file");
    }

    #[test]
    fn errors_are_fixed_phrases_that_carry_no_transcript_text() {
        let (tmp, _) = setup("/w", "{\"secretmark\":\"hunter2\"}\n");
        let root = tmp.path().join("projects");
        let mut a = args("/w");
        a.session_id = "bad/id".to_string();
        let e = fs_tail(&root, &a).unwrap_err();
        let shown = format!("{e:?} {}", e.message());
        assert!(!shown.contains("secretmark") && !shown.contains("hunter2"));
        assert!(
            !shown.contains(root.to_str().unwrap()),
            "no host path either"
        );
    }

    // OMPTAIL. The bucket rule's roots exist nowhere, so nothing on the test
    // host can alias them.
    const OMP_HOME: &str = "/kb-omp-test-home/u";
    const OMP_TMP: &str = "/kb-omp-test-tmp";
    /// A cwd under `OMP_HOME` and the bucket omp files it in.
    const OMP_CWD: &str = "/kb-omp-test-home/u/work/proj";
    const OMP_BUCKET: &str = "-work-proj";
    /// omp's file-safe timestamps; the names sort by time.
    const OLDER: &str = "2026-01-01T00-00-00-000Z";
    const NEWER: &str = "2026-01-02T03-04-05-006Z";
    const OTHER_SID: &str = "ffffffff-0000-4000-8000-000000000000";

    /// `<root>/sessions/<bucket>/<stamp>_<SID>.jsonl` with `body`.
    fn omp_file(root: &Path, bucket: &str, stamp: &str, body: &str) -> PathBuf {
        let dir = root.join("sessions").join(bucket);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{stamp}_{SID}.jsonl"));
        std::fs::write(&file, body).unwrap();
        file
    }

    fn omp_tail(root: &Path, a: &TailArgs) -> Result<FsTailData, RunnerError> {
        let sessions = root.join("sessions");
        let budget = REPLY_BUDGET_BYTES;
        fs_tail_omp_with(&sessions, OMP_HOME, OMP_TMP, a, budget, GLOB_CAP)
    }

    /// The lines an omp read answers, or the refusal's code, with the scan
    /// capped at `cap` buckets.
    fn omp_scan(root: &Path, a: &TailArgs, cap: usize) -> Result<String, &'static str> {
        let sessions = root.join("sessions");
        let budget = REPLY_BUDGET_BYTES;
        fs_tail_omp_with(&sessions, OMP_HOME, OMP_TMP, a, budget, cap)
            .map(|d| d.lines)
            .map_err(|e| e.code())
    }

    fn omp_lines(root: &Path, a: &TailArgs) -> Result<String, &'static str> {
        omp_scan(root, a, GLOB_CAP)
    }

    /// The omp root for `[agent dir, config dir, home]` as the env has them.
    fn omp_root(env: [Option<&str>; 3]) -> Option<String> {
        let [agent, config, home] = env.map(|v| v.map(OsString::from));
        let root = omp_sessions_root_from(agent, config, home)?;
        Some(root.to_string_lossy().into_owned())
    }

    #[test]
    fn the_omp_root_follows_the_env_overrides() {
        let home = Some("/home/u");
        // The agent dir wins over the config dir and the home.
        let got = omp_root([Some("/agent"), Some("cfg"), home]);
        assert_eq!(got.as_deref(), Some("/agent/sessions"));
        let got = omp_root([Some("/agent"), None, None]);
        assert_eq!(got.as_deref(), Some("/agent/sessions"));
        // Else the config dir under the home, `.omp` by default.
        let got = omp_root([None, Some(".cfg"), home]);
        assert_eq!(got.as_deref(), Some("/home/u/.cfg/agent/sessions"));
        let got = omp_root([None, None, home]);
        assert_eq!(got.as_deref(), Some("/home/u/.omp/agent/sessions"));
        // Set but empty is unset.
        let got = omp_root([Some(""), Some(""), home]);
        assert_eq!(got.as_deref(), Some("/home/u/.omp/agent/sessions"));
        // No agent dir and no home: no root.
        assert_eq!(omp_root([None, Some("cfg"), None]), None);
        assert_eq!(omp_root([None, None, Some("")]), None);
    }

    #[test]
    fn the_omp_bucket_follows_omps_rule() {
        let b = |cwd| omp_bucket_name(cwd, "/home/u", "/tmp");
        assert_eq!(b("/home/u/project/kb"), "-project-kb");
        assert_eq!(b("/home/u"), "-");
        assert_eq!(b("/home/u/"), "-");
        assert_eq!(b("/tmp/x"), "-tmp-x");
        assert_eq!(b("/tmp"), "-tmp");
        assert_eq!(b("/opt/a:b"), "--opt-a-b--");
        assert_eq!(b("/"), "----");
        // A prefix match respects path segments.
        assert_eq!(b("/home/user2/x"), "--home-user2-x--");
        // omp's corners: a `:` in a relative part, a `..`-led relative part.
        assert_eq!(b("/home/u/a:b/c"), "-a-b-c");
        assert_eq!(b("/home/u/..x"), "--home-u-..x--");
        // The temp root is checked first, wherever it nests.
        let nested = omp_bucket_name("/home/u/tmp/x", "/home/u", "/home/u/tmp");
        assert_eq!(nested, "-tmp-x");
        // An unset home matches nothing.
        let unset = omp_bucket_name("/home/u/x", "", "/tmp");
        assert_eq!(unset, "--home-u-x--");
    }

    #[test]
    fn an_omp_transcript_is_found_in_its_cwd_bucket() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        // The first line stands for omp's title slot: an ordinary line here.
        let body = format!("{{\"type\":\"title\"}}\n{}", lines_of(4));
        omp_file(root, OMP_BUCKET, NEWER, &body);
        // A cwd under the temp root and one under neither root.
        omp_file(root, "-tmp-x", NEWER, &lines_of(1));
        omp_file(root, "--opt-a-b--", NEWER, &lines_of(2));

        let d = omp_tail(root, &args(OMP_CWD)).unwrap();
        assert_eq!(d.lines, body);
        assert_eq!(d.start_offset, 0);
        assert_eq!(d.next_offset, body.len() as u64);
        assert_eq!(d.size, body.len() as u64);
        assert!(!d.truncated_restart && !d.fragment_dropped);
        assert!(d.inode > 0);
        let in_tmp = format!("{OMP_TMP}/x");
        assert_eq!(omp_lines(root, &args(&in_tmp)), Ok(lines_of(1)));
        assert_eq!(omp_lines(root, &args("/opt/a:b")), Ok(lines_of(2)));
    }

    #[test]
    fn the_newest_of_two_omp_matches_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        omp_file(root, OMP_BUCKET, OLDER, &lines_of(2));
        omp_file(root, OMP_BUCKET, NEWER, &lines_of(5));
        // Another session's later file and this session's artifact folder
        // are not matches.
        let dir = root.join("sessions").join(OMP_BUCKET);
        let other = format!("2027-01-01T00-00-00-000Z_{OTHER_SID}.jsonl");
        std::fs::write(dir.join(other), lines_of(9)).unwrap();
        std::fs::create_dir(dir.join(format!("{NEWER}_{SID}"))).unwrap();

        assert_eq!(omp_lines(root, &args(OMP_CWD)), Ok(lines_of(5)));
        // The scan takes the newest of a bucket too.
        assert_eq!(omp_lines(root, &args("")), Ok(lines_of(5)));
    }

    #[test]
    fn an_omp_bucket_miss_falls_back_to_the_other_buckets() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        omp_file(root, "--some-other-place--", NEWER, &lines_of(2));
        // The cwd's bucket does not exist: the scan finds the file.
        assert_eq!(omp_lines(root, &args(OMP_CWD)), Ok(lines_of(2)));
        // The cwd's bucket exists and holds no match: the same.
        std::fs::create_dir_all(root.join("sessions").join(OMP_BUCKET)).unwrap();
        assert_eq!(omp_lines(root, &args(OMP_CWD)), Ok(lines_of(2)));
        // No cwd at all: scan only.
        assert_eq!(omp_lines(root, &args("")), Ok(lines_of(2)));
        // A session with no file anywhere.
        let mut a = args(OMP_CWD);
        a.session_id = OTHER_SID.to_string();
        assert_eq!(omp_lines(root, &a), Err("not-found"));
        // No sessions folder at all.
        let empty = tempfile::tempdir().unwrap();
        let root = empty.path();
        assert_eq!(omp_lines(root, &args(OMP_CWD)), Err("not-found"));
    }

    #[test]
    fn the_omp_scan_is_capped() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let sessions = root.join("sessions");
        for i in 0..6 {
            std::fs::create_dir_all(sessions.join(format!("--decoy-{i}--"))).unwrap();
        }
        omp_file(root, "--real--", NEWER, &lines_of(2));
        // Where the scan meets the real bucket (the folder's own order).
        let at = std::fs::read_dir(sessions)
            .unwrap()
            .flatten()
            .position(|e| e.file_name().to_str() == Some("--real--"))
            .unwrap();
        let a = args("");
        assert_eq!(omp_scan(root, &a, at), Err("not-found"));
        assert_eq!(omp_scan(root, &a, at + 1), Ok(lines_of(2)));
        assert_eq!(omp_scan(root, &a, 0), Err("not-found"));
    }

    #[test]
    fn a_symlinked_omp_match_or_bucket_is_refused_and_never_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let name = format!("{NEWER}_{SID}.jsonl");
        std::fs::write(outside.join(&name), "{\"secretmark\":1}\n").unwrap();

        // The newest match is a symlink: refused, and the older regular
        // file is not served in its place.
        let older = omp_file(root, OMP_BUCKET, OLDER, &lines_of(2));
        let link = older.with_file_name(&name);
        std::os::unix::fs::symlink(outside.join(&name), link).unwrap();
        let e = omp_tail(root, &args(OMP_CWD)).unwrap_err();
        assert_eq!(e.code(), "not-a-file");
        assert!(!format!("{e:?} {}", e.message()).contains("secretmark"));
        // The scan skips it: no cwd means no bucket of its own.
        assert_eq!(omp_lines(root, &args("")), Err("not-found"));

        // The bucket itself is a symlink out of the sessions folder.
        std::os::unix::fs::symlink(&outside, root.join("sessions").join("-linked")).unwrap();
        let linked = format!("{OMP_HOME}/linked");
        let e = omp_tail(root, &args(&linked)).unwrap_err();
        assert_eq!(e.code(), "not-a-file");
        assert!(!format!("{e:?} {}", e.message()).contains("secretmark"));
        assert_eq!(omp_lines(root, &args("")), Err("not-found"));
    }

    #[test]
    fn a_non_regular_omp_match_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("sessions").join(OMP_BUCKET);
        std::fs::create_dir_all(dir.join(format!("{NEWER}_{SID}.jsonl"))).unwrap();
        assert_eq!(omp_lines(root, &args(OMP_CWD)), Err("not-a-file"));
    }

    #[test]
    fn an_invalid_omp_session_id_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        omp_file(root, OMP_BUCKET, NEWER, &lines_of(1));
        for sid in ["../x", "..", "a/b", "/etc/passwd", "a.jsonl", ""] {
            let mut a = args(OMP_CWD);
            a.session_id = sid.to_string();
            assert_eq!(omp_lines(root, &a), Err("bad-request"), "{sid:?}");
        }
    }

    #[test]
    fn an_omp_delta_reads_what_was_appended() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let file = omp_file(root, OMP_BUCKET, NEWER, &lines_of(3));
        let first = omp_tail(root, &args(OMP_CWD)).unwrap();
        let mut f = std::fs::OpenOptions::new().append(true).open(file).unwrap();
        f.write_all(b"{\"n\":9998}\n{\"n\":9999}\n").unwrap();
        let mut a = args(OMP_CWD);
        a.from = Some(first.next_offset);
        a.inode = Some(first.inode);
        let d = omp_tail(root, &a).unwrap();
        assert_eq!(d.lines, "{\"n\":9998}\n{\"n\":9999}\n");
        assert_eq!(d.start_offset, first.next_offset);
        assert!(!d.truncated_restart);
        a.from = Some(d.next_offset);
        let idle = omp_tail(root, &a).unwrap();
        assert_eq!(idle.lines, "");
        assert_eq!(idle.next_offset, d.next_offset);
    }

    #[test]
    fn an_omp_file_replaced_by_rename_is_a_restart_window() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let file = omp_file(root, OMP_BUCKET, NEWER, &lines_of(6));
        let first = omp_tail(root, &args(OMP_CWD)).unwrap();
        // omp's full rewrite: a temp file renamed over the transcript.
        let rewrite = file.with_file_name("rewrite.tmp");
        std::fs::write(&rewrite, lines_of(20)).unwrap();
        std::fs::rename(&rewrite, &file).unwrap();
        let mut a = args(OMP_CWD);
        a.from = Some(first.next_offset);
        a.inode = Some(first.inode);
        let d = omp_tail(root, &a).unwrap();
        assert!(d.truncated_restart, "a changed inode is a rewrite");
        assert_ne!(d.inode, first.inode);
        assert_eq!(d.lines, lines_of(20));
        assert_eq!(d.start_offset, 0);
    }

    #[test]
    fn the_public_omp_read_takes_the_sessions_folder() {
        let tmp = tempfile::tempdir().unwrap();
        omp_file(tmp.path(), "--anywhere--", NEWER, &lines_of(2));
        let sessions = tmp.path().join("sessions");
        // Whatever this process's home and temp root are, the scan finds it.
        for cwd in ["", "/work/proj"] {
            let d = fs_tail_omp(&sessions, &args(cwd)).unwrap();
            assert_eq!(d.lines, lines_of(2), "{cwd:?}");
        }
        // A Claude read of the same folder does not see omp's naming.
        let e = fs_tail(&sessions, &args("")).unwrap_err();
        assert_eq!(e.code(), "not-found");
    }
}
