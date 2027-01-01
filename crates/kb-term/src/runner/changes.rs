//! The `fs_changes` op: every changed file of a session's launch working
//! directory, with its line counts and without its text (that is `fs_diff`,
//! one file at a time).
//!
//! **The rules are those of [`diff`](crate::runner::diff)** and its git calls
//! are made by the same code: a fixed argv, a cleared environment, one
//! deadline for the whole request, a byte cap on what git prints. The caller
//! chooses one of two bases and names no path, so nothing it sends reaches
//! git. Every call is limited to the launch directory (`-- .`), and what is
//! outside it is never listed.
//!
//! **Another copy.** A caller may name a copy of the same repository by the id
//! [`copies`](crate::runner::copies) gave it; then the folder of that copy is
//! what is read, under the same rules. What the answer says of the place it read
//! ([`FsChangesPlace`]) is asked last: a check that fails leaves its fact out and
//! costs no file of the list.
//!
//! **Not everything is named.** A path on the hard deny list
//! ([`files::denied`]) is counted, and so is one whose name is no plain text.
//!
//! **Bounded.** At most [`MAX_FILES`] entries in path order, with the number
//! of the others. A new folder with more than [`FOLDER_FILES_MAX`] files is
//! one entry with a count: a build output nobody ignored must not push the
//! real changes out of the list. A smaller one is listed file by file, so
//! that new files can be read like changed ones. The lines of new files are
//! counted up to [`COUNT_MAX_BYTES`] per request.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::path::Path;

use crate::runner::copies::{self, base_name};
use crate::runner::diff::{diff_argv, is_binary, Ctx, Out, DIFF_MAX_BYTES, HEAD, NO_COMMIT};
use crate::runner::files;
use crate::runner::own_copy;
use crate::runner::place::place_in;
use crate::runner::RunnerError;
use crate::wire::{
    ChangedData, FsBase, FsChangeStatus, FsChangedFile, FsChangesData, FsChangesPlace,
    FsChangesState, FsCopy, FsOwnCopy, PlaceData,
};

/// Most entries one answer holds.
pub const MAX_FILES: usize = 500;

/// A new folder with more files than this is one entry.
pub const FOLDER_FILES_MAX: usize = 50;

/// Most bytes of one of git's lists that are read.
const LIST_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Most bytes of new files that are read to count their lines.
const COUNT_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The changed files under `root`. Blocking: run it off the async workers.
pub fn fs_changes(root: &Path, base: FsBase) -> Result<FsChangesData, RunnerError> {
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    fs_changes_in(root, base, &path_env)
}

/// How many files under `cwd` have what no commit has. Blocking: run it off the
/// async workers.
pub fn changed_in(cwd: &Path) -> Result<ChangedData, RunnerError> {
    if !cwd.is_absolute() {
        return Err(RunnerError::NotFound("the folder is gone".to_string()));
    }
    let data = fs_changes(cwd, FsBase::Head)?;
    let counts = matches!(data.state, FsChangesState::Listed) && !data.truncated;
    let named = data.files.iter().map(|f| f.count.unwrap_or(1));
    let all = named.fold(data.more.saturating_add(data.unnamed), u32::saturating_add);
    Ok(ChangedData {
        files: counts.then_some(all),
    })
}

/// [`fs_changes`] in the copy `copy` of the repository `cwd` is in.
pub fn fs_changes_of(
    cwd: &Path,
    copy: Option<&str>,
    base: FsBase,
) -> Result<FsChangesData, RunnerError> {
    let Some(id) = copy else {
        return fs_changes(cwd, base);
    };
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    let copy = copies::find(cwd, id)?;
    let root = Path::new(&copy.folder).to_path_buf();
    read(&root, base, &path_env, Some(copy))
}

/// [`fs_changes`] with an explicit `PATH` to look `git` up in.
pub fn fs_changes_in(
    root: &Path,
    base: FsBase,
    path_env: &OsStr,
) -> Result<FsChangesData, RunnerError> {
    read(root, base, path_env, None)
}

/// `copy`: what is known of `root` already, when it is another copy.
fn read(
    root: &Path,
    base: FsBase,
    path_env: &OsStr,
    copy: Option<FsCopy>,
) -> Result<FsChangesData, RunnerError> {
    if !root.is_dir() {
        return Err(RunnerError::NotFound(
            "the working directory is gone".to_string(),
        ));
    }
    let Some(ctx) = Ctx::new(root, path_env) else {
        return Ok(empty(FsChangesState::NoGit, None));
    };
    if !ctx.in_work_tree()? {
        return Ok(empty(FsChangesState::NotARepo, None));
    }
    let mut data = compare(&ctx, root, base)?;
    data.place = place(&ctx, copy);
    Ok(data)
}

/// What is said of the folder that was read. `None`: git did not say where it is.
fn place(ctx: &Ctx, copy: Option<FsCopy>) -> Option<FsChangesPlace> {
    let mut own_copy = None;
    let (folder, name, main, branch) = match copy {
        Some(c) => (c.folder, c.name, c.main, c.branch),
        None => {
            let at = place_in(ctx).ok()?;
            let main = at.copy.is_none();
            own_copy = ways_out(ctx, &at);
            let name = at.copy.or_else(|| base_name(at.main.as_deref()?))?;
            (at.root?, name, main, at.branch)
        }
    };
    let own = ctx.own_commits(branch.as_deref());
    Some(FsChangesPlace {
        folder,
        name,
        main,
        branch,
        commits: own.count,
        default_branch: own.on_default,
        compare_with: own.compare_with,
        own_copy,
    })
}

/// Where the work of a copy that kb made can go; `None` for every other folder,
/// and when git did not say.
fn ways_out(ctx: &Ctx, at: &PlaceData) -> Option<FsOwnCopy> {
    if !own_copy::is_own(at.main.as_deref()?, at.root.as_deref()?) {
        return None;
    }
    let remotes = ctx.ask(&["remote"]).ok().filter(|o| o.code == Some(0))?;
    let (main_branch, _) = copies::registered(ctx).ok()?;
    Some(FsOwnCopy {
        main_branch,
        remote: !remotes.stdout.trim_ascii().is_empty(),
    })
}

fn compare(ctx: &Ctx, root: &Path, base: FsBase) -> Result<FsChangesData, RunnerError> {
    let (target, base_label) = match base {
        FsBase::Head => match ctx.commit_of(HEAD)? {
            Some(id) => (HEAD.to_string(), Some(id.chars().take(7).collect())),
            None => (NO_COMMIT.to_string(), None),
        },
        FsBase::Branch => match ctx.branch_base()? {
            None => return Ok(empty(FsChangesState::NoBase, None)),
            Some(b) if b.is_head => return Ok(empty(FsChangesState::OnBase, Some(b.label))),
            Some(b) => (b.commit, Some(b.label)),
        },
    };

    let mut list = Listing::default();
    list.add_tracked(ctx, &target)?;
    list.add_new(ctx)?;
    Ok(list.finish(root, base_label))
}

fn empty(state: FsChangesState, base_label: Option<String>) -> FsChangesData {
    FsChangesData {
        state,
        base_label,
        files: Vec::new(),
        more: 0,
        unnamed: 0,
        truncated: false,
        place: None,
    }
}

/// The changed lines of a file, as far as they are known.
#[derive(Clone, Copy, Default)]
struct Lines {
    added: Option<u32>,
    removed: Option<u32>,
    binary: bool,
}

/// One entry before its file is looked at.
struct Found {
    status: FsChangeStatus,
    /// What git counted; `None` for a new file, whose lines are counted here.
    lines: Option<Lines>,
    /// Only for a folder.
    count: Option<u32>,
}

#[derive(Default)]
struct Listing {
    /// In path order.
    found: BTreeMap<String, Found>,
    unnamed: u32,
    truncated: bool,
}

/// The complete NUL-terminated records of `out`: the end of a list that was
/// cut is no record.
fn records(out: &[u8]) -> Vec<&[u8]> {
    let mut all: Vec<&[u8]> = out.split(|b| *b == 0).collect();
    all.pop();
    all
}

impl Listing {
    /// `raw` when it may be named, else it is only counted.
    fn name(&mut self, raw: &[u8]) -> Option<String> {
        let name = std::str::from_utf8(raw)
            .ok()
            .filter(|n| !n.chars().any(char::is_control) && !files::denied(Path::new(n)));
        if name.is_none() {
            self.unnamed += 1;
        }
        name.map(str::to_string)
    }

    /// The files git knows: name and kind of change, then the line counts.
    fn add_tracked(&mut self, ctx: &Ctx, target: &str) -> Result<(), RunnerError> {
        // A submodule counts as changed when its recorded commit differs. Git
        // is not started inside it, where the settings above do not hold.
        let argv = |kind: &'static str| {
            diff_argv(
                target,
                &[kind, "-z", "--relative", "--ignore-submodules=dirty"],
            )
        };
        let names = ctx.run(&argv("--name-status"), ".", LIST_MAX_BYTES)?;
        let counts = ctx.run(&argv("--numstat"), ".", LIST_MAX_BYTES)?;
        for out in [&names, &counts] {
            if out.code != Some(0) && !out.capped {
                return Err(RunnerError::Io("git diff failed".to_string()));
            }
        }
        self.truncated |= names.capped;

        let mut lines: HashMap<&[u8], Lines> = HashMap::new();
        for record in records(&counts.stdout) {
            let mut parts = record.splitn(3, |b| *b == b'\t');
            if let (Some(added), Some(removed), Some(path)) =
                (parts.next(), parts.next(), parts.next())
            {
                let counted = Lines {
                    added: number(added),
                    removed: number(removed),
                    // Git writes `-` for both.
                    binary: added == b"-",
                };
                lines.insert(path, counted);
            }
        }
        for pair in records(&names.stdout).chunks_exact(2) {
            let status = match pair[0].first() {
                Some(b'A') => FsChangeStatus::Added,
                Some(b'D') => FsChangeStatus::Deleted,
                _ => FsChangeStatus::Modified,
            };
            let Some(path) = self.name(pair[1]) else {
                continue;
            };
            let found = Found {
                status,
                lines: Some(lines.get(pair[1]).copied().unwrap_or_default()),
                count: None,
            };
            self.found.insert(path, found);
        }
        Ok(())
    }

    /// The files git does not know and is not told to ignore.
    fn add_new(&mut self, ctx: &Ctx) -> Result<(), RunnerError> {
        let folded = others(ctx, &["--directory", "--no-empty-directory"])?;
        self.truncated |= folded.capped;
        // Git names a folder with nothing tracked in it once, ending in `/`.
        // `./` is the launch directory itself: its files are what is wanted.
        let mut folders: Vec<&[u8]> = records(&folded.stdout)
            .into_iter()
            .filter(|p| p.ends_with(b"/") && *p != b"./")
            .collect();
        folders.sort_unstable();
        let whole;
        let all = if records(&folded.stdout).iter().any(|p| p.ends_with(b"/")) {
            whole = others(ctx, &[])?;
            self.truncated |= whole.capped;
            &whole.stdout
        } else {
            &folded.stdout
        };

        let mut inside: BTreeMap<&[u8], Vec<String>> = BTreeMap::new();
        for raw in records(all) {
            // No folder of the list is inside another one, so the last one
            // before a path is the only one that can hold it.
            let at = folders.partition_point(|f| *f <= raw);
            let folder = at
                .checked_sub(1)
                .map(|i| folders[i])
                .filter(|f| raw.starts_with(f));
            let Some(path) = self.name(raw) else {
                continue;
            };
            match folder {
                Some(f) => inside.entry(f).or_default().push(path),
                None => self.add_untracked(path, None),
            }
        }
        for (folder, paths) in inside {
            if paths.len() <= FOLDER_FILES_MAX {
                for path in paths {
                    self.add_untracked(path, None);
                }
            } else if let Some(name) = self.name(folder) {
                self.add_untracked(name, Some(paths.len() as u32));
            }
        }
        Ok(())
    }

    fn add_untracked(&mut self, path: String, count: Option<u32>) {
        // Git ends the name of a folder that is a repository of its own with
        // `/` and lists nothing of it.
        let count = count.or_else(|| path.ends_with('/').then_some(0));
        // A file that left the index and is still on disk is in both lists:
        // what its diff shows is what the first one says.
        self.found.entry(path).or_insert(Found {
            status: FsChangeStatus::Untracked,
            lines: None,
            count,
        });
    }

    /// Cut the list, then look at the files that stay.
    fn finish(self, root: &Path, base_label: Option<String>) -> FsChangesData {
        let more = self.found.len().saturating_sub(MAX_FILES) as u32;
        let mut budget = COUNT_MAX_BYTES;
        let files = self
            .found
            .into_iter()
            .take(MAX_FILES)
            .map(|(path, f)| {
                let lines = match (f.lines, f.count) {
                    (Some(lines), _) => lines,
                    (None, Some(_)) => Lines::default(),
                    (None, None) => count_new(root, &path, &mut budget),
                };
                FsChangedFile {
                    stamp: stamp(root, &path),
                    path,
                    status: f.status,
                    added: lines.added,
                    removed: lines.removed,
                    binary: lines.binary,
                    count: f.count,
                }
            })
            .collect();
        FsChangesData {
            state: FsChangesState::Listed,
            base_label,
            files,
            more,
            unnamed: self.unnamed,
            truncated: self.truncated,
            place: None,
        }
    }
}

fn others(ctx: &Ctx, extra: &[&str]) -> Result<Out, RunnerError> {
    let mut argv = vec![
        "--no-pager",
        "--literal-pathspecs",
        "-c",
        "core.fsmonitor=false",
        "ls-files",
        "--others",
        "--exclude-standard",
        "-z",
    ];
    argv.extend_from_slice(extra);
    let out = ctx.run(&argv, ".", LIST_MAX_BYTES)?;
    if out.code != Some(0) && !out.capped {
        return Err(RunnerError::Io("git ls-files failed".to_string()));
    }
    Ok(out)
}

fn number(digits: &[u8]) -> Option<u32> {
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// The lines of a new file. Not counted: one that is too large to be shown
/// anyway, and every one after the budget of the request is spent.
fn count_new(root: &Path, path: &str, budget: &mut u64) -> Lines {
    let not_counted = Lines::default();
    let limit = DIFF_MAX_BYTES as u64;
    let size = match std::fs::symlink_metadata(root.join(path)) {
        Ok(m) if m.is_file() && m.len() <= limit && m.len() <= *budget => m.len(),
        _ => return not_counted,
    };
    *budget -= size;
    // The contained open of a download, as for the text itself.
    let Ok((_, bytes)) = files::fs_get(root, path, 0, limit) else {
        return not_counted;
    };
    if is_binary(&bytes) {
        return Lines {
            binary: true,
            ..not_counted
        };
    }
    Lines {
        added: Some(bytes.split_inclusive(|b| *b == b'\n').count() as u32),
        removed: Some(0),
        binary: false,
    }
}

/// Another value after the file was written again.
fn stamp(root: &Path, path: &str) -> String {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(root.join(path)) {
        Ok(m) => format!("{}.{:09}-{}", m.mtime(), m.mtime_nsec(), m.len()),
        Err(_) => "gone".to_string(),
    }
}
