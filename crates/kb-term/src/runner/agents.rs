//! `fs_agents` (AGENTS): which files the agents of a harness session write
//! beside its transcript, for the daemon's Agents panel; and the paths of those
//! files, for `fs_tail` with a `side`.
//!
//! The session's transcript is found first, by the same code as `fs_tail`
//! (`runner::tail`). Everything here is looked for in ONE folder: the one next
//! to that transcript with the same name. So a file of another session cannot
//! be listed or read. Only these shapes are looked for:
//!
//! * Claude, in `<sid>/`: `subagents/agent-<id>.jsonl`,
//!   `subagents/workflows/<run>/agent-<id>.jsonl` and `journal.jsonl` there,
//!   `workflows/<run>.json`, `workflows/scripts/<name>-<run>.js` (its name
//!   only);
//! * omp, in `<timestamp>_<sid>/`: `<id>.jsonl`, and `<parent>/<id>.jsonl` for
//!   the agents that the agent `<parent>` started.
//!
//! Every open and every folder listing goes through the same `openat2` as the
//! file routes, beneath the harness's transcript folder and without following
//! symbolic links. Every name that becomes a part of a path is checked before.
//!
//! **Bounded.** The files of the 64 newest runs, 400 files in all. The journal,
//! the result file and the script of a listed run always have their place; the
//! rest goes to the newest agent files, and `more` says how many were left out.
//! The `.meta.json` texts have a bound of their own: past it, the older agents
//! are listed without one.
//!
//! **The layout is the harness's own and not documented.** A folder that is not
//! there is an empty answer, never an error. No line of a transcript or a
//! journal is parsed here, and no name or content is in a log or an error.

use std::path::{Path, PathBuf};

use crate::runner::tail::valid_session_id;
use crate::runner::RunnerError;
use crate::wire::{FsAgentsData, FsSide, FsTailData};

/// Most runs whose files are listed.
pub const MAX_RUNS: usize = 64;
/// Most files in one answer.
pub const MAX_FILES: usize = 400;
/// The largest `.meta.json` that is sent along.
pub const META_MAX_BYTES: u64 = 8 * 1024;
/// Most bytes of `.meta.json` texts in one answer, as they are on the wire. The
/// daemon refuses a reply that is too long as a whole.
pub const META_TOTAL_BYTES: usize = 1024 * 1024;
/// The largest result file of a run that is read.
pub const RUN_FILE_MAX_BYTES: u64 = 1024 * 1024;

/// An omp agent's name as a part of a path: no separator, no leading dot (so
/// never `.` or `..`), no control character, at most 128 bytes. It is wider than
/// a session id because omp names nested agents `Parent.Child`.
pub fn valid_agent_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control())
}

fn bad_side() -> RunnerError {
    RunnerError::BadRequest("side does not name a file of this harness".to_string())
}

/// The folder beside the transcript `transcript`, which has its name.
fn side_folder(transcript: &Path) -> PathBuf {
    transcript.with_extension("")
}

fn agent_file(id: &str) -> String {
    format!("agent-{id}.jsonl")
}

/// The path of `side` beneath the harness folder, for the session whose
/// transcript is `transcript`. A name that is no plain token is refused before
/// it is a part of any path.
pub(crate) fn side_path(
    transcript: &Path,
    side: &FsSide,
    omp: bool,
) -> Result<PathBuf, RunnerError> {
    let dir = side_folder(transcript);
    let token = |name: &str| {
        if valid_session_id(name) {
            Ok(())
        } else {
            Err(bad_side())
        }
    };
    if omp {
        // omp has no runs: its only side files are agents.
        let FsSide::Agent {
            run: None,
            parent,
            id,
        } = side
        else {
            return Err(bad_side());
        };
        if !valid_agent_name(id) || !parent.as_deref().is_none_or(valid_agent_name) {
            return Err(bad_side());
        }
        let dir = match parent {
            Some(parent) => dir.join(parent),
            None => dir,
        };
        return Ok(dir.join(format!("{id}.jsonl")));
    }
    match side {
        FsSide::Agent {
            run,
            parent: None,
            id,
        } => {
            token(id)?;
            let dir = dir.join("subagents");
            let dir = match run {
                Some(run) => {
                    token(run)?;
                    dir.join("workflows").join(run)
                }
                None => dir,
            };
            Ok(dir.join(agent_file(id)))
        }
        FsSide::Agent { .. } => Err(bad_side()),
        FsSide::Journal { run } => {
            token(run)?;
            Ok(dir
                .join("subagents")
                .join("workflows")
                .join(run)
                .join("journal.jsonl"))
        }
        FsSide::Run { run } => {
            token(run)?;
            Ok(dir.join("workflows").join(format!("{run}.json")))
        }
    }
}

/// The two bounds of a listing (tests use smaller ones).
#[derive(Debug, Clone, Copy)]
pub struct Caps {
    pub runs: usize,
    pub files: usize,
}

impl Default for Caps {
    fn default() -> Self {
        Self {
            runs: MAX_RUNS,
            files: MAX_FILES,
        }
    }
}

/// `fs_agents` for a Claude session beneath the `projects` folder.
pub fn fs_agents(
    projects: &Path,
    session_id: &str,
    cwd: &str,
) -> Result<FsAgentsData, RunnerError> {
    fs_agents_with(projects, session_id, cwd, Caps::default())
}

#[cfg(target_os = "linux")]
pub(crate) use linux::read_run_file;
#[cfg(target_os = "linux")]
pub use linux::{fs_agents_omp, fs_agents_with};

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::{BTreeMap, BTreeSet};
    use std::io::Read;
    use std::os::fd::{AsRawFd, OwnedFd};

    use super::*;
    use crate::runner::files::sys::{fstat, kind, ls, open_beneath};
    use crate::runner::tail::{escaped_len, locate_claude, locate_omp_here, Located};
    use crate::wire::{FsAgentFile, FsAgentFileKind};

    /// The result file of a run, whole: it is one JSON document, not lines.
    pub(crate) fn read_run_file(fd: OwnedFd) -> Result<FsTailData, RunnerError> {
        let st = fstat(fd.as_raw_fd())?;
        if kind(&st) != libc::S_IFREG {
            return Err(RunnerError::NotAFile("not a regular file".to_string()));
        }
        let mut bytes = Vec::new();
        // One byte over the cap tells a file that grew since the stat.
        std::fs::File::from(fd)
            .take(RUN_FILE_MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| RunnerError::Io("read failed".to_string()))?;
        let size = bytes.len() as u64;
        if size > RUN_FILE_MAX_BYTES {
            return Err(RunnerError::TooLarge(
                "the result file of the run is over 1 MiB".to_string(),
            ));
        }
        Ok(FsTailData {
            inode: st.st_ino,
            size,
            start_offset: 0,
            next_offset: size,
            truncated_restart: false,
            fragment_dropped: false,
            lines: String::from_utf8_lossy(&bytes).into_owned(),
        })
    }

    /// What a listing needs of one file.
    #[derive(Debug, Clone, Copy)]
    struct Seen {
        size: u64,
        mtime_ms: i64,
        inode: u64,
    }

    /// The folder beside one transcript, and how to look into it.
    struct Side<'a> {
        /// The harness folder, by path (listings) and opened (files).
        root_path: &'a Path,
        root: OwnedFd,
        dir: PathBuf,
    }

    impl<'a> Side<'a> {
        fn of(root_path: &'a Path, found: Located) -> Self {
            Self {
                root_path,
                dir: side_folder(&found.rel),
                root: found.root,
            }
        }

        /// Every name in `<side folder>/<rel>`; none when the folder is not
        /// there or is a symbolic link. The contained listing of the file
        /// routes is used for its names alone: its filter says "skip" to each,
        /// so its own cap on entries does not apply.
        fn names(&self, rel: &str) -> Result<Vec<String>, RunnerError> {
            let names = std::cell::RefCell::new(Vec::new());
            let collect = |name: &str| {
                names.borrow_mut().push(name.to_string());
                true
            };
            match ls(self.root_path, &self.dir.join(rel), &collect) {
                Ok(_) => Ok(names.into_inner()),
                Err(RunnerError::NotFound(_) | RunnerError::NotAFile(_)) => Ok(Vec::new()),
                Err(e) => Err(e),
            }
        }

        fn open(&self, rel: &str) -> Option<(OwnedFd, libc::stat)> {
            let fd = open_beneath(self.root.as_raw_fd(), &self.dir.join(rel)).ok()?;
            let st = fstat(fd.as_raw_fd()).ok()?;
            Some((fd, st))
        }

        /// A regular file; anything else, a symbolic link included, is not
        /// there.
        fn file(&self, rel: &str) -> Option<Seen> {
            let (_, st) = self.open(rel)?;
            (kind(&st) == libc::S_IFREG).then(|| Seen {
                size: st.st_size.max(0) as u64,
                mtime_ms: mtime_ms(&st),
                inode: st.st_ino,
            })
        }

        fn folder_mtime_ms(&self, rel: &str) -> Option<i64> {
            let (_, st) = self.open(rel)?;
            (kind(&st) == libc::S_IFDIR).then(|| mtime_ms(&st))
        }

        /// The text of a small file; `None` when it is over the bound.
        fn small_text(&self, rel: &str) -> Option<String> {
            let (fd, st) = self.open(rel)?;
            if kind(&st) != libc::S_IFREG {
                return None;
            }
            let mut bytes = Vec::new();
            std::fs::File::from(fd)
                .take(META_MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            (bytes.len() as u64 <= META_MAX_BYTES)
                .then(|| String::from_utf8_lossy(&bytes).into_owned())
        }
    }

    fn mtime_ms(st: &libc::stat) -> i64 {
        st.st_mtime * 1000 + st.st_mtime_nsec / 1_000_000
    }

    fn entry(kind: FsAgentFileKind, seen: Seen) -> FsAgentFile {
        FsAgentFile {
            kind,
            run: None,
            parent: None,
            id: None,
            size: seen.size,
            mtime_ms: seen.mtime_ms,
            inode: seen.inode,
            meta: None,
            has_output: false,
        }
    }

    /// The agent id in a Claude file name.
    fn claude_agent_id(name: &str) -> Option<&str> {
        name.strip_prefix("agent-")?
            .strip_suffix(".jsonl")
            .filter(|id| valid_session_id(id))
    }

    /// Newest first; the names only settle files of the same instant.
    fn newest_first(files: &mut [FsAgentFile]) {
        files.sort_by(|a, b| {
            b.mtime_ms
                .cmp(&a.mtime_ms)
                .then_with(|| (&a.run, &a.parent, &a.id).cmp(&(&b.run, &b.parent, &b.id)))
        });
    }

    /// Keep the newest `room` agent files and count the rest into `more`.
    fn cut(agents: &mut Vec<FsAgentFile>, room: usize, more: &mut usize) {
        newest_first(agents);
        *more += agents.len().saturating_sub(room);
        agents.truncate(room);
    }

    fn answer(mut files: Vec<FsAgentFile>, more: usize) -> FsAgentsData {
        newest_first(&mut files);
        FsAgentsData {
            files,
            more: u32::try_from(more).unwrap_or(u32::MAX),
        }
    }

    /// One run before its agents are looked at.
    #[derive(Default)]
    struct Run {
        folder: bool,
        end: Option<Seen>,
        newest_ms: i64,
    }

    /// [`fs_agents`] with the caps chosen by the caller.
    pub fn fs_agents_with(
        projects: &Path,
        session_id: &str,
        cwd: &str,
        caps: Caps,
    ) -> Result<FsAgentsData, RunnerError> {
        let side = Side::of(projects, locate_claude(projects, session_id, cwd)?);
        let mut more = 0usize;

        // Every run, from its folder and from its result file.
        let mut runs: BTreeMap<String, Run> = BTreeMap::new();
        for run in side.names("subagents/workflows")? {
            if !valid_session_id(&run) {
                continue;
            }
            if let Some(ms) = side.folder_mtime_ms(&format!("subagents/workflows/{run}")) {
                let r = runs.entry(run).or_default();
                r.folder = true;
                r.newest_ms = r.newest_ms.max(ms);
            }
        }
        for name in side.names("workflows")? {
            let Some(run) = name.strip_suffix(".json").filter(|r| valid_session_id(r)) else {
                continue;
            };
            if let Some(seen) = side.file(&format!("workflows/{name}")) {
                let r = runs.entry(run.to_string()).or_default();
                r.end = Some(seen);
                r.newest_ms = r.newest_ms.max(seen.mtime_ms);
            }
        }
        let mut runs: Vec<(String, Run)> = runs.into_iter().collect();
        runs.sort_by(|a, b| b.1.newest_ms.cmp(&a.1.newest_ms).then(a.0.cmp(&b.0)));

        // The files that tell about a run as a whole.
        let scripts = side.names("workflows/scripts")?;
        let mut files = Vec::new();
        let mut agent_names: Vec<(Option<&str>, String)> = Vec::new();
        for (i, (run, r)) in runs.iter().enumerate() {
            let folder = format!("subagents/workflows/{run}");
            let names = if r.folder {
                side.names(&folder)?
            } else {
                Vec::new()
            };
            let ids = names.iter().filter_map(|n| claude_agent_id(n));
            if i >= caps.runs {
                let journal = names.iter().any(|n| n == "journal.jsonl");
                more += ids.count() + usize::from(journal) + usize::from(r.end.is_some());
                continue;
            }
            agent_names.extend(ids.map(|id| (Some(run.as_str()), id.to_string())));
            if let Some(seen) = side.file(&format!("{folder}/journal.jsonl")) {
                files.push(FsAgentFile {
                    run: Some(run.clone()),
                    ..entry(FsAgentFileKind::Journal, seen)
                });
            }
            if let Some(seen) = r.end {
                files.push(FsAgentFile {
                    run: Some(run.clone()),
                    ..entry(FsAgentFileKind::Run, seen)
                });
            }
            let suffix = format!("-{run}.js");
            let script = scripts.iter().find_map(|name| {
                let given = name.strip_suffix(&suffix).filter(|n| !n.is_empty())?;
                Some((given, side.file(&format!("workflows/scripts/{name}"))?))
            });
            if let Some((given, seen)) = script {
                files.push(FsAgentFile {
                    run: Some(run.clone()),
                    id: Some(given.to_string()),
                    ..entry(FsAgentFileKind::Script, seen)
                });
            }
        }

        // The agents: those the session started itself, then the runs' from the
        // newest on. The runs are in that order already, so once enough files of
        // runs are at hand the older ones are only counted, not looked at: a
        // cold look costs the disk a seek each. The direct agents do not count
        // for that: they can all be older than the newest run's.
        let room = caps.files.saturating_sub(files.len());
        let mut agents = Vec::new();
        let direct = side.names("subagents")?;
        let direct = direct.iter().filter_map(|n| claude_agent_id(n));
        let direct = direct.map(|id| (None, id.to_string()));
        let mut left: Option<&str> = None;
        let mut of_runs = 0usize;
        for (run, id) in direct.chain(agent_names) {
            // A run is looked at whole or not at all: the names in a folder have
            // no order in time.
            if of_runs >= room && run.is_some() && run != left {
                more += 1;
                continue;
            }
            left = run;
            let stem = match run {
                Some(run) => format!("subagents/workflows/{run}/agent-{id}"),
                None => format!("subagents/agent-{id}"),
            };
            if let Some(seen) = side.file(&format!("{stem}.jsonl")) {
                of_runs += usize::from(run.is_some());
                agents.push(FsAgentFile {
                    run: run.map(str::to_string),
                    id: Some(id),
                    ..entry(FsAgentFileKind::Agent, seen)
                });
            }
        }
        cut(&mut agents, room, &mut more);
        let mut left = META_TOTAL_BYTES;
        for a in &mut agents {
            let id = a.id.as_deref().unwrap_or_default();
            a.meta = side.small_text(&match &a.run {
                Some(run) => format!("subagents/workflows/{run}/agent-{id}.meta.json"),
                None => format!("subagents/agent-{id}.meta.json"),
            });
            let size = a.meta.as_ref().map_or(0, |m| escaped_len(m.as_bytes()));
            let Some(rest) = left.checked_sub(size) else {
                a.meta = None;
                break;
            };
            left = rest;
        }
        files.append(&mut agents);
        Ok(answer(files, more))
    }

    /// `fs_agents` for an omp session beneath omp's `sessions` folder.
    pub fn fs_agents_omp(
        sessions: &Path,
        session_id: &str,
        cwd: &str,
    ) -> Result<FsAgentsData, RunnerError> {
        let side = Side::of(sessions, locate_omp_here(sessions, session_id, cwd)?);
        let mut agents = Vec::new();
        let top = omp_agents(&side, None, &mut agents)?;
        for (parent, has_folder) in &top {
            if *has_folder {
                omp_agents(&side, Some(parent), &mut agents)?;
            }
        }
        let mut more = 0;
        cut(&mut agents, MAX_FILES, &mut more);
        Ok(answer(agents, more))
    }

    /// The agent files in one omp folder, added to `agents`. Answers each
    /// agent's name and whether a folder of that name is beside it.
    fn omp_agents(
        side: &Side<'_>,
        parent: Option<&str>,
        agents: &mut Vec<FsAgentFile>,
    ) -> Result<Vec<(String, bool)>, RunnerError> {
        let names: BTreeSet<String> = side.names(parent.unwrap_or("."))?.into_iter().collect();
        let mut found = Vec::new();
        for name in &names {
            let Some(id) = name.strip_suffix(".jsonl").filter(|n| valid_agent_name(n)) else {
                continue;
            };
            let rel = match parent {
                Some(parent) => format!("{parent}/{name}"),
                None => name.clone(),
            };
            let Some(seen) = side.file(&rel) else {
                continue;
            };
            agents.push(FsAgentFile {
                parent: parent.map(str::to_string),
                id: Some(id.to_string()),
                has_output: names.contains(&format!("{id}.md")),
                ..entry(FsAgentFileKind::Agent, seen)
            });
            found.push((id.to_string(), names.contains(id)));
        }
        Ok(found)
    }
}

#[cfg(not(target_os = "linux"))]
fn unsupported() -> RunnerError {
    RunnerError::Internal(
        "openat2 is unavailable on this platform; file access is refused".to_string(),
    )
}

#[cfg(not(target_os = "linux"))]
pub fn fs_agents_with(
    _projects: &Path,
    _session_id: &str,
    _cwd: &str,
    _caps: Caps,
) -> Result<FsAgentsData, RunnerError> {
    Err(unsupported())
}

#[cfg(not(target_os = "linux"))]
pub fn fs_agents_omp(
    _sessions: &Path,
    _session_id: &str,
    _cwd: &str,
) -> Result<FsAgentsData, RunnerError> {
    Err(unsupported())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::runner::tail::{fs_tail, fs_tail_omp, project_slug, TailArgs};
    use crate::wire::{FsAgentFile, FsAgentFileKind};

    const SID: &str = "0a1b2c3d-0000-4000-8000-000000000000";
    const OTHER_SID: &str = "ffffffff-0000-4000-8000-000000000000";
    const CWD: &str = "/work/proj";

    /// `<tmp>/projects/<slug>` with an empty transcript of `SID`.
    fn claude() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("projects");
        let dir = root.join(project_slug(CWD));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{SID}.jsonl")), "{\"main\":1}\n").unwrap();
        (tmp, root, dir.join(SID))
    }

    /// Write `rel` beneath `dir`, last changed `age` seconds before now.
    fn put(dir: &Path, rel: &str, body: &str, age: u64) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        let at = SystemTime::now() - Duration::from_secs(age);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(at).unwrap();
    }

    fn list(root: &Path) -> FsAgentsData {
        fs_agents(root, SID, CWD).unwrap()
    }

    fn agent(run: Option<&str>, parent: Option<&str>, id: &str) -> FsSide {
        FsSide::Agent {
            run: run.map(str::to_string),
            parent: parent.map(str::to_string),
            id: id.to_string(),
        }
    }

    fn tail_args(side: FsSide) -> TailArgs {
        TailArgs {
            session_id: SID.to_string(),
            cwd: CWD.to_string(),
            from: None,
            inode: None,
            max_bytes: None,
            side: Some(side),
        }
    }

    fn read(root: &Path, side: FsSide) -> Result<String, &'static str> {
        fs_tail(root, &tail_args(side))
            .map(|d| d.lines)
            .map_err(|e| e.code())
    }

    /// `kind run/parent/id` of each listed file.
    fn names(data: &FsAgentsData) -> Vec<String> {
        let name = |f: &FsAgentFile| {
            let part = |p: &Option<String>| p.clone().unwrap_or_else(|| "-".to_string());
            let (run, parent, id) = (part(&f.run), part(&f.parent), part(&f.id));
            format!("{:?} {run}/{parent}/{id}", f.kind).to_lowercase()
        };
        data.files.iter().map(name).collect()
    }

    #[test]
    fn a_session_without_agents_is_an_empty_list_and_a_missing_one_is_not_found() {
        let (_tmp, root, _) = claude();
        let empty = FsAgentsData {
            files: Vec::new(),
            more: 0,
        };
        assert_eq!(list(&root), empty);
        let e = fs_agents(&root, OTHER_SID, CWD).unwrap_err();
        assert_eq!(e.code(), "not-found");
        let e = fs_agents(&root, "../x", CWD).unwrap_err();
        assert_eq!(e.code(), "bad-request");
    }

    #[test]
    fn a_claude_session_lists_its_fixed_shapes_newest_first() {
        let (_tmp, root, dir) = claude();
        put(&dir, "subagents/agent-a1.jsonl", "{}\n", 50);
        put(&dir, "subagents/agent-a1.meta.json", "{\"m\":1}", 50);
        put(
            &dir,
            "subagents/workflows/r1/agent-b1.jsonl",
            "{}\n{}\n",
            10,
        );
        put(&dir, "subagents/workflows/r1/journal.jsonl", "{}\n", 20);
        put(&dir, "workflows/scripts/my-wave-r1.js", "x", 60);
        put(&dir, "workflows/r0.json", "{}", 70);
        // None of these is one of the shapes.
        put(&dir, "subagents/notes.jsonl", "{}\n", 1);
        put(&dir, "subagents/agent-a.b.jsonl", "{}\n", 1);
        put(&dir, "subagents/workflows/r1/other.jsonl", "{}\n", 1);
        put(&dir, "workflows/scripts/saved.js", "x", 1);
        put(&dir, "tool-results/x.txt", "x", 1);

        let data = list(&root);
        assert_eq!(
            names(&data),
            [
                "agent r1/-/b1",
                "journal r1/-/-",
                "agent -/-/a1",
                "script r1/-/my-wave",
                "run r0/-/-",
            ]
        );
        assert_eq!(data.more, 0);
        assert_eq!(data.files[0].size, 6);
        assert_eq!(data.files[0].meta, None);
        assert_eq!(data.files[2].meta.as_deref(), Some("{\"m\":1}"));
        assert!(data.files.iter().all(|f| f.inode > 0 && f.mtime_ms > 0));
    }

    #[test]
    fn a_large_meta_file_is_left_out() {
        let (_tmp, root, dir) = claude();
        put(&dir, "subagents/agent-a1.jsonl", "{}\n", 1);
        let fits = "x".repeat(META_MAX_BYTES as usize);
        put(&dir, "subagents/agent-a1.meta.json", &fits, 1);
        assert_eq!(list(&root).files[0].meta.as_ref(), Some(&fits));
        put(&dir, "subagents/agent-a1.meta.json", &format!("{fits}x"), 1);
        assert_eq!(list(&root).files[0].meta, None);
    }

    #[test]
    fn the_caps_keep_the_newest_and_count_the_rest() {
        let (_tmp, root, dir) = claude();
        for i in 0..4u64 {
            let run = format!("subagents/workflows/r{i}");
            put(&dir, &format!("{run}/journal.jsonl"), "{}\n", 100 * i + 1);
            for a in 0..3u64 {
                let name = format!("{run}/agent-a{i}{a}.jsonl");
                put(&dir, &name, "{}\n", 100 * i + a + 2);
            }
            // The result file sets the order of the runs.
            put(&dir, &format!("workflows/r{i}.json"), "{}", 100 * i);
            let folder = std::fs::File::open(dir.join(&run)).unwrap();
            folder
                .set_modified(SystemTime::now() - Duration::from_secs(100 * i))
                .unwrap();
        }
        let caps = Caps { runs: 3, files: 10 };
        let data = fs_agents_with(&root, SID, CWD, caps).unwrap();
        // Three runs with two files each leave room for four agents: those of
        // the newest run and the newest one of the next.
        assert_eq!(data.files.len(), 10);
        let agents: Vec<_> = data
            .files
            .iter()
            .filter(|f| f.kind == FsAgentFileKind::Agent)
            .filter_map(|f| f.id.clone())
            .collect();
        assert_eq!(agents, ["a00", "a01", "a02", "a10"]);
        // Two of r1, three of r2, and the five files of r3.
        assert_eq!(data.more, 10);
        // Every file is listed or counted.
        assert_eq!(data.files.len() + data.more as usize, 4 * 5);
    }

    #[test]
    fn many_older_agents_of_the_session_do_not_push_out_a_new_run() {
        let (_tmp, root, dir) = claude();
        for i in 0..6u64 {
            put(
                &dir,
                &format!("subagents/agent-d{i}.jsonl"),
                "{}\n",
                500 + i,
            );
        }
        let run = "subagents/workflows/r1";
        put(&dir, &format!("{run}/journal.jsonl"), "{}\n", 1);
        for i in 0..2u64 {
            put(&dir, &format!("{run}/agent-n{i}.jsonl"), "{}\n", 1 + i);
        }
        let caps = Caps { runs: 3, files: 5 };
        let data = fs_agents_with(&root, SID, CWD, caps).unwrap();
        let agents: Vec<_> = data
            .files
            .iter()
            .filter(|f| f.kind == FsAgentFileKind::Agent)
            .filter_map(|f| f.id.clone())
            .collect();
        assert_eq!(agents, ["n0", "n1", "d0", "d1"]);
        assert_eq!(data.more, 4);
    }

    #[test]
    fn the_meta_texts_of_one_answer_are_bounded_as_a_whole() {
        let (_tmp, root, dir) = claude();
        // A control character is six bytes on the wire.
        let meta = "\u{1}".repeat(META_MAX_BYTES as usize);
        let fit = META_TOTAL_BYTES / (6 * META_MAX_BYTES as usize);
        for i in 0..fit + 3 {
            let name = format!("subagents/agent-a{i:03}");
            put(&dir, &format!("{name}.jsonl"), "{}\n", i as u64 + 1);
            put(&dir, &format!("{name}.meta.json"), &meta, 1);
        }
        let data = list(&root);
        assert_eq!(data.files.len(), fit + 3, "every agent is listed");
        // The newest have theirs.
        let with: Vec<bool> = data.files.iter().map(|f| f.meta.is_some()).collect();
        assert!(with[..fit].iter().all(|m| *m));
        assert!(!with[fit..].iter().any(|m| *m));
    }

    #[test]
    fn a_side_file_is_read_like_a_transcript_and_a_run_file_whole() {
        let (_tmp, root, dir) = claude();
        put(&dir, "subagents/agent-a1.jsonl", "{\"a\":1}\n{\"half", 1);
        put(
            &dir,
            "subagents/workflows/r1/agent-b1.jsonl",
            "{\"b\":1}\n",
            1,
        );
        put(
            &dir,
            "subagents/workflows/r1/journal.jsonl",
            "{\"j\":1}\n",
            1,
        );
        put(&dir, "workflows/r1.json", "{\n \"no\": \"newline\"}", 1);
        let run = |r: &str| FsSide::Run { run: r.to_string() };
        assert_eq!(
            read(&root, agent(None, None, "a1")),
            Ok("{\"a\":1}\n".into())
        );
        assert_eq!(
            read(&root, agent(Some("r1"), None, "b1")),
            Ok("{\"b\":1}\n".into())
        );
        let journal = FsSide::Journal { run: "r1".into() };
        assert_eq!(read(&root, journal), Ok("{\"j\":1}\n".into()));
        assert_eq!(
            read(&root, run("r1")),
            Ok("{\n \"no\": \"newline\"}".into())
        );
        // An agent of a run is not one the session started, and back.
        assert_eq!(read(&root, agent(None, None, "b1")), Err("not-found"));
        assert_eq!(read(&root, agent(Some("r1"), None, "a1")), Err("not-found"));
        assert_eq!(read(&root, run("r2")), Err("not-found"));
        // The bound of a result file.
        let big = "x".repeat(RUN_FILE_MAX_BYTES as usize);
        put(&dir, "workflows/r3.json", &big, 1);
        assert_eq!(read(&root, run("r3")).map(|t| t.len()), Ok(big.len()));
        put(&dir, "workflows/r3.json", &format!("{big}x"), 1);
        assert_eq!(read(&root, run("r3")), Err("too-large"));
    }

    #[test]
    fn a_side_delta_resumes_like_the_transcripts() {
        let (_tmp, root, dir) = claude();
        put(&dir, "subagents/agent-a1.jsonl", "{\"a\":1}\n", 1);
        let first = fs_tail(&root, &tail_args(agent(None, None, "a1"))).unwrap();
        put(
            &dir,
            "subagents/agent-a1.jsonl",
            "{\"a\":1}\n{\"a\":2}\n",
            0,
        );
        let mut args = tail_args(agent(None, None, "a1"));
        args.from = Some(first.next_offset);
        args.inode = Some(first.inode);
        let next = fs_tail(&root, &args).unwrap();
        assert_eq!(next.lines, "{\"a\":2}\n");
        assert!(!next.truncated_restart);
    }

    #[test]
    fn a_name_that_is_no_plain_token_never_becomes_a_path() {
        let (tmp, root, dir) = claude();
        put(&dir, "subagents/agent-a1.jsonl", "{\"a\":1}\n", 1);
        // What a climbing name would reach.
        put(tmp.path(), "outside.json", "{\"secretmark\":1}", 1);
        put(&dir, "subagents/agent-x/y.jsonl", "{\"secretmark\":1}\n", 1);
        let bad = [
            "",
            ".",
            "..",
            "../x",
            "x/y",
            "/etc/passwd",
            "a.b",
            "a\0b",
            "a b",
        ];
        for name in bad {
            for side in [
                agent(None, None, name),
                agent(Some("r1"), None, name),
                agent(Some(name), None, "a1"),
                FsSide::Journal { run: name.into() },
                FsSide::Run { run: name.into() },
            ] {
                assert_eq!(read(&root, side), Err("bad-request"), "{name:?}");
            }
        }
        // Claude has no nested folders.
        assert_eq!(
            read(&root, agent(None, Some("a1"), "a1")),
            Err("bad-request")
        );
    }

    #[test]
    fn a_symbolic_link_is_neither_listed_nor_read() {
        use std::os::unix::fs::symlink;

        let (tmp, root, dir) = claude();
        let outside = tmp.path().join("outside");
        put(&outside, "agent-c1.jsonl", "{\"secretmark\":1}\n", 1);
        put(&dir, "subagents/workflows/r1/agent-b1.jsonl", "{}\n", 1);
        // A linked run folder, a linked file and a linked meta file.
        symlink(&outside, dir.join("subagents/workflows/r2")).unwrap();
        let file = outside.join("agent-c1.jsonl");
        symlink(&file, dir.join("subagents/agent-c1.jsonl")).unwrap();
        let meta = dir.join("subagents/workflows/r1/agent-b1.meta.json");
        symlink(&file, meta).unwrap();
        let data = list(&root);
        assert_eq!(names(&data), ["agent r1/-/b1"]);
        assert_eq!(data.files[0].meta, None);
        assert!(read(&root, agent(Some("r2"), None, "c1")).is_err());
        assert!(read(&root, agent(None, None, "c1")).is_err());

        // The folder of the session itself is a link.
        let (_tmp2, root2, dir2) = claude();
        symlink(&dir, &dir2).unwrap();
        assert_eq!(names(&list(&root2)), Vec::<String>::new());
        assert!(read(&root2, agent(Some("r1"), None, "b1")).is_err());
    }

    #[test]
    fn another_sessions_agents_are_not_this_sessions() {
        let (_tmp, root, dir) = claude();
        let other = dir.with_file_name(OTHER_SID);
        put(&other, "subagents/agent-o1.jsonl", "{\"o\":1}\n", 1);
        assert_eq!(names(&list(&root)), Vec::<String>::new());
        assert_eq!(read(&root, agent(None, None, "o1")), Err("not-found"));
    }

    // omp. The cwd's own bucket is not needed: the bounded scan finds the
    // session in whatever bucket it is.

    /// `<tmp>/sessions/-proj/<stamp>_<SID>` beside an empty transcript.
    fn omp() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("sessions");
        let dir = root.join("-proj");
        std::fs::create_dir_all(&dir).unwrap();
        let stem = format!("2026-01-02T03-04-05-006Z_{SID}");
        std::fs::write(dir.join(format!("{stem}.jsonl")), "{\"main\":1}\n").unwrap();
        (tmp, root, dir.join(stem))
    }

    fn omp_read(root: &Path, side: FsSide) -> Result<String, &'static str> {
        fs_tail_omp(root, &tail_args(side))
            .map(|d| d.lines)
            .map_err(|e| e.code())
    }

    #[test]
    fn an_omp_session_lists_its_agents_and_those_they_started() {
        let (_tmp, root, dir) = omp();
        assert_eq!(names(&fs_agents_omp(&root, SID, "").unwrap()).len(), 0);
        put(&dir, "Explorer.jsonl", "{\"e\":1}\n", 30);
        put(&dir, "Explorer.md", "done", 30);
        put(&dir, "Explorer/Explorer.Routes.jsonl", "{\"r\":1}\n", 20);
        // Listed, because only its first record tells that it is no agent.
        put(&dir, "changes.jsonl", "{\"type\":\"change\"}\n", 10);
        // A folder without an agent of its name, a hidden file, another kind.
        put(&dir, "local/x.jsonl", "{}\n", 1);
        put(&dir, ".hidden.jsonl", "{}\n", 1);
        put(&dir, "1.bash.log", "x", 1);

        let data = fs_agents_omp(&root, SID, "").unwrap();
        assert_eq!(
            names(&data),
            [
                "agent -/-/changes",
                "agent -/explorer/explorer.routes",
                "agent -/-/explorer",
            ]
        );
        let outputs: Vec<bool> = data.files.iter().map(|f| f.has_output).collect();
        assert_eq!(outputs, [false, false, true]);
        assert_eq!(
            omp_read(&root, agent(None, None, "Explorer")),
            Ok("{\"e\":1}\n".into())
        );
        assert_eq!(
            omp_read(&root, agent(None, Some("Explorer"), "Explorer.Routes")),
            Ok("{\"r\":1}\n".into())
        );
    }

    #[test]
    fn an_omp_agent_name_never_climbs() {
        let (_tmp, root, dir) = omp();
        put(&dir, "A.jsonl", "{}\n", 1);
        put(
            dir.parent().unwrap(),
            "outside.jsonl",
            "{\"secretmark\":1}\n",
            1,
        );
        let long = "x".repeat(129);
        for name in [
            "",
            ".",
            "..",
            "../outside",
            "a/b",
            "a\\b",
            ".x",
            "a\0b",
            &long,
        ] {
            for side in [agent(None, None, name), agent(None, Some(name), "A")] {
                assert_eq!(omp_read(&root, side), Err("bad-request"), "{name:?}");
            }
        }
        // omp has no runs.
        for side in [
            agent(Some("r1"), None, "A"),
            FsSide::Journal { run: "r1".into() },
            FsSide::Run { run: "r1".into() },
        ] {
            assert_eq!(omp_read(&root, side), Err("bad-request"));
        }
    }
}
