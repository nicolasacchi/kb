//! The history of many lines of one file for the price of one: what
//! [`super::line_timeline`] says about each of them, from a single walk.
//!
//! `git log -L` answers for one line and reads the history of the file each
//! time. A file has one blame region per edit that is still visible, hundreds
//! in a large one, so asking git for each took from seconds to minutes. Here
//! git prints every change of the file once, and the lines are carried back
//! through the changes in memory.
//!
//! # The same answer as git
//!
//! [`step`] is the arithmetic of git's own `line-log.c`, over the same hunks
//! (plain Myers, no context, no indent heuristic). A test compares the two on
//! generated histories. Two cases are rare and go back to git for the rest of
//! that line: a merge that changed the line against every parent, where git
//! follows them all, and a file whose former name is in doubt.
//!
//! The order of the commits is git's except around merges, where
//! `--topo-order` may place two unrelated commits either way.

use super::timeline::{log_ranges, Result, TimelineEntry, TimelineError};
use crate::git::user_git;
use std::collections::HashMap;
use std::path::Path;
use std::process::Output;
use std::sync::Arc;

/// Lines `start..end`, counted from 0.
pub(super) type Range = (u32, u32);

/// One change between a file and the version before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hunk {
    old: Range,
    new: Range,
}

/// Where a line asked about has got to.
struct Tracked {
    /// Its place in the request.
    line: usize,
    /// What it was at the commit being looked at. One line grows into the
    /// block it replaced, so this is a set.
    at: Vec<Range>,
}

/// One commit that changed the file, or a merge.
struct Commit<'a> {
    sha: &'a str,
    entry: Arc<TimelineEntry>,
    /// Parents in the repository.
    real_parents: usize,
    /// The nearest older commits of this list, in the order of the parents.
    parents: Vec<&'a str>,
    changes: Vec<Change<'a>>,
}

/// What a commit changed against one parent.
#[derive(Default)]
struct Change<'a> {
    parent: Option<&'a str>,
    creates: bool,
    hunks: Vec<Hunk>,
}

/// Where a file that first appears in a commit comes from.
enum Origin {
    New,
    Renamed {
        from: String,
        hunks: Vec<Hunk>,
    },
    /// Only `git log -L` can tell.
    Unclear,
}

/// The [`super::line_timeline`] of each of `lines` (counted from 1), in their
/// order. The lines are those of the file in the work tree; one that is not
/// committed yet has no history, or that of the lines it replaces.
pub fn line_timelines(
    repo_root: &Path,
    path: &str,
    lines: &[u32],
    max_entries: usize,
) -> Result<Vec<Vec<Arc<TimelineEntry>>>> {
    let mut found = vec![Vec::new(); lines.len()];
    if lines.is_empty() || max_entries == 0 {
        return Ok(found);
    }
    let unsaved = hunks_in(&diff(repo_root, &["HEAD", "--", path])?);
    let alive = lines
        .iter()
        .enumerate()
        .map(|(line, &n)| Tracked {
            line,
            at: step(&[(n.saturating_sub(1), n)], &unsaved).1,
        })
        .filter(|t| !t.at.is_empty())
        .collect();
    let mut names = vec![("HEAD".to_string(), path.to_string(), alive)];
    while let Some((from, path, alive)) = names.pop() {
        let out = history_of(repo_root, &from, &path)?;
        let commits = parse_history(&out);
        let mut waiting: HashMap<&str, Vec<Tracked>> = HashMap::new();
        if let Some(newest) = commits.first() {
            waiting.insert(newest.sha, alive);
        }
        for commit in &commits {
            let Some(here) = waiting.remove(commit.sha) else {
                continue;
            };
            let first_here = commit.real_parents <= 1
                && (commit.parents.is_empty() || commit.changes.iter().any(|c| c.creates));
            if first_here {
                let origin = match commit.real_parents {
                    0 => Origin::New,
                    _ => origin_of(repo_root, commit.sha, &path)?,
                };
                let mut before = Vec::new();
                for tracked in here {
                    let found = &mut found[tracked.line];
                    match &origin {
                        Origin::New => found.push(commit.entry.clone()),
                        Origin::Renamed { hunks, .. } => {
                            before.extend(carry(tracked, hunks, &commit.entry, found, max_entries));
                        }
                        Origin::Unclear => {
                            ask_git(repo_root, commit.sha, &path, &tracked, found, max_entries)?;
                        }
                    }
                }
                if let (Origin::Renamed { from, .. }, false) = (origin, before.is_empty()) {
                    names.push((format!("{}^", commit.sha), from, before));
                }
                continue;
            }
            for tracked in here {
                // A parent that has the same lines is the one git follows,
                // and the merge itself did nothing to them.
                let unchanged = commit.parents.iter().find_map(|parent| {
                    let (touched, at) = step(&tracked.at, commit.hunks_against(parent));
                    (!touched).then_some((*parent, at))
                });
                let found = &mut found[tracked.line];
                if let Some((parent, at)) = unchanged {
                    let line = tracked.line;
                    waiting
                        .entry(parent)
                        .or_default()
                        .push(Tracked { line, at });
                } else if commit.real_parents > 1 {
                    ask_git(repo_root, commit.sha, &path, &tracked, found, max_entries)?;
                } else {
                    let parent = commit.parents[0];
                    let hunks = commit.hunks_against(parent);
                    let before = carry(tracked, hunks, &commit.entry, found, max_entries);
                    waiting.entry(parent).or_default().extend(before);
                }
            }
        }
    }
    Ok(found)
}

impl Commit<'_> {
    fn hunks_against(&self, parent: &str) -> &[Hunk] {
        self.changes
            .iter()
            .find(|c| c.parent == Some(parent))
            .map_or(&[], |c| &c.hunks)
    }
}

/// Take a line across the change of one commit: note the commit if it touched
/// the line, and return what the line was before, unless nothing is left to
/// look for.
fn carry(
    tracked: Tracked,
    hunks: &[Hunk],
    entry: &Arc<TimelineEntry>,
    found: &mut Vec<Arc<TimelineEntry>>,
    max_entries: usize,
) -> Option<Tracked> {
    let (touched, at) = step(&tracked.at, hunks);
    if touched {
        found.push(entry.clone());
    }
    let line = tracked.line;
    (!at.is_empty() && found.len() < max_entries).then_some(Tracked { line, at })
}

/// The rest of one line's history, from `sha` back, by git itself.
fn ask_git(
    repo_root: &Path,
    sha: &str,
    path: &str,
    tracked: &Tracked,
    found: &mut Vec<Arc<TimelineEntry>>,
    max_entries: usize,
) -> Result<()> {
    let left = max_entries - found.len();
    let rest = log_ranges(repo_root, sha, path, &tracked.at, left)?;
    found.extend(rest.into_iter().map(Arc::new));
    Ok(())
}

// --- the arithmetic of line-log.c -------------------------------------------

/// Carry `ranges` of a file across `hunks` to the version before them. The
/// flag says whether a hunk touched them; then they include all the lines
/// that hunk replaced, and none where it only added.
fn step(ranges: &[Range], hunks: &[Hunk]) -> (bool, Vec<Range>) {
    let touched = touched_by(ranges, hunks);
    let mut before = shifted(&without(ranges, &touched), hunks);
    before.extend(touched.iter().map(|h| h.old));
    before.sort_unstable();
    (!touched.is_empty(), joined(before))
}

fn touched_by(ranges: &[Range], hunks: &[Hunk]) -> Vec<Hunk> {
    let mut out = Vec::new();
    let mut j = 0;
    for hunk in hunks {
        while j < ranges.len() && hunk.new.0 > ranges[j].1 {
            j += 1;
        }
        let Some(range) = ranges.get(j) else { break };
        if hunk.new.1 > range.0 && range.1 > hunk.new.0 {
            out.push(*hunk);
        }
    }
    out
}

/// `ranges` less the new side of `hunks`.
fn without(ranges: &[Range], hunks: &[Hunk]) -> Vec<Range> {
    let mut out = Vec::new();
    for &(mut start, end) in ranges {
        for &Hunk { new, .. } in hunks {
            if new.1 <= start || new.0 >= end {
                continue;
            }
            if start < new.0 {
                out.push((start, new.0));
            }
            start = new.1;
        }
        if start < end {
            out.push((start, end));
        }
    }
    out
}

/// Move ranges no hunk touches to where they were before the hunks.
fn shifted(ranges: &[Range], hunks: &[Hunk]) -> Vec<Range> {
    let mut hunks = hunks.iter().peekable();
    let mut offset = 0i64;
    ranges
        .iter()
        .map(|&(start, end)| {
            while let Some(h) = hunks.next_if(|h| h.new.0 <= start) {
                offset += i64::from(h.old.1 - h.old.0) - i64::from(h.new.1 - h.new.0);
            }
            let moved = |n: u32| (i64::from(n) + offset) as u32;
            (moved(start), moved(end))
        })
        .collect()
}

/// Sorted ranges, without empty ones and with those that meet made one.
fn joined(ranges: Vec<Range>) -> Vec<Range> {
    let mut out: Vec<Range> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        if start == end {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.1 >= start => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

// --- what git prints --------------------------------------------------------

/// The diff git's line history works with, whatever the configuration says.
const DIFF: &[&str] = &[
    "-U0",
    "--inter-hunk-context=0",
    "--diff-algorithm=myers",
    "--no-indent-heuristic",
    "--no-renames",
    "--text",
    "--no-color",
];

fn succeed(out: Output) -> Result<Vec<u8>> {
    if out.status.success() {
        return Ok(out.stdout);
    }
    Err(TimelineError::GitFailed {
        status: out.status.code().unwrap_or(-1),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

fn diff(repo_root: &Path, what: &[&str]) -> Result<Vec<u8>> {
    let args = ["--literal-pathspecs", "diff"]
        .iter()
        .chain(DIFF)
        .chain(what);
    let out = user_git(repo_root, args).output();
    succeed(out.map_err(TimelineError::Spawn)?)
}

/// Every commit up to `from` that changed `path`, and every merge, each with
/// its changes against every parent.
fn history_of(repo_root: &Path, from: &str, path: &str) -> Result<Vec<u8>> {
    let args = ["-c", "log.follow=false", "--literal-pathspecs", "log"]
        .iter()
        .chain(&["--pretty=raw", "--no-decorate"])
        .chain(&["--parents", "--full-history"])
        .chain(&["--topo-order", "--diff-merges=separate", "-p"])
        .chain(DIFF)
        .chain(&[from, "--", path])
        .copied()
        .collect::<Vec<_>>();
    let out = user_git(repo_root, args).output();
    succeed(out.map_err(TimelineError::Spawn)?)
}

fn parse_history(out: &[u8]) -> Vec<Commit<'_>> {
    let mut commits: Vec<Commit<'_>> = Vec::new();
    // Inside the first of the entries a merge has, one for each parent.
    let mut first = false;
    let mut subject_open = false;
    for line in out.split(|&b| b == b'\n') {
        if let Some(rest) = line.strip_prefix(b"commit ") {
            // `<sha> <parent>... (from <parent>)`, the last for a merge only.
            let Ok(rest) = std::str::from_utf8(rest) else {
                continue;
            };
            let (shas, from) = match rest.split_once(" (from ") {
                Some((shas, from)) => (shas, Some(from.trim_end_matches(')'))),
                None => (rest, None),
            };
            let mut shas = shas.split(' ');
            let sha = shas.next().unwrap_or_default();
            first = commits.last().is_none_or(|c| c.sha != sha);
            if first {
                subject_open = true;
                commits.push(Commit {
                    sha,
                    entry: Arc::new(TimelineEntry {
                        sha: sha.to_string(),
                        author_time: 0,
                        subject: String::new(),
                    }),
                    real_parents: 0,
                    parents: shas.collect(),
                    changes: Vec::new(),
                });
            }
            if let Some(commit) = commits.last_mut() {
                commit.changes.push(Change {
                    parent: from.or(commit.parents.first().copied()),
                    ..Change::default()
                });
            }
            continue;
        }
        let Some(commit) = commits.last_mut() else {
            continue;
        };
        if let Some(change) = commit.changes.last_mut() {
            if line.starts_with(b"new file mode ") {
                change.creates = true;
            } else if let Some(hunk) = parse_hunk(line) {
                change.hunks.push(hunk);
            }
        }
        if !first {
            continue;
        }
        let Some(entry) = Arc::get_mut(&mut commit.entry) else {
            continue;
        };
        if line.starts_with(b"parent ") {
            commit.real_parents += 1;
        } else if line.starts_with(b"author ") {
            // `author Name <mail> <seconds> <zone>`
            let mut words = line.rsplit(|&b| b == b' ').skip(1);
            let seconds = words.next().and_then(|w| std::str::from_utf8(w).ok());
            entry.author_time = seconds.and_then(|s| s.parse().ok()).unwrap_or_default();
        } else if let (true, Some(text)) = (subject_open, line.strip_prefix(b"    ")) {
            // `%s`: the first paragraph on one line.
            let text = String::from_utf8_lossy(text);
            match (text.trim_end(), entry.subject.is_empty()) {
                ("", true) => {}
                ("", false) => subject_open = false,
                (text, true) => entry.subject.push_str(text),
                (text, false) => {
                    entry.subject.push(' ');
                    entry.subject.push_str(text);
                }
            }
        }
    }
    commits
}

fn hunks_in(diff: &[u8]) -> Vec<Hunk> {
    diff.split(|&b| b == b'\n').filter_map(parse_hunk).collect()
}

/// `@@ -<start>[,<count>] +<start>[,<count>] @@`
fn parse_hunk(line: &[u8]) -> Option<Hunk> {
    let line = std::str::from_utf8(line.strip_prefix(b"@@ -")?.split(|&b| b == b'@').next()?);
    let (old, new) = line.ok()?.trim_end().split_once(" +")?;
    let side = |s: &str| {
        let (start, count) = s.split_once(',').unwrap_or((s, "1"));
        let (start, count): (u32, u32) = (start.parse().ok()?, count.parse().ok()?);
        // Of no lines git names the line before.
        let start = if count == 0 { start } else { start - 1 };
        Some((start, start + count))
    };
    Some(Hunk {
        old: side(old)?,
        new: side(new)?,
    })
}

/// The name `path` had before commit `sha`, in which it first appears.
fn origin_of(repo_root: &Path, sha: &str, path: &str) -> Result<Origin> {
    let parent = format!("{sha}^");
    let out = user_git(
        repo_root,
        [
            "diff-tree",
            "-r",
            "-z",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            &parent,
            sha,
        ],
    )
    .output()
    .map_err(TimelineError::Spawn)?;
    if !out.status.success() {
        // A shallow clone ends here.
        return Ok(Origin::New);
    }
    // `:<mode> <mode> <blob> <blob> <letter>` NUL `<path>` NUL
    let mut fields = out.stdout.split(|&b| b == 0);
    let mut deleted: Vec<(&[u8], &[u8])> = Vec::new();
    let mut blob: &[u8] = b"";
    while let (Some(what), Some(name)) = (fields.next(), fields.next()) {
        let what: Vec<&[u8]> = what.split(|&b| b == b' ').collect();
        match what[..] {
            [mode, _, old, _, b"D"] if mode != b":160000" => deleted.push((old, name)),
            [_, _, _, new, b"A"] if name == path.as_bytes() => blob = new,
            _ => {}
        }
    }
    if deleted.is_empty() {
        return Ok(Origin::New);
    }
    let mut same = deleted.iter().filter(|(old, _)| *old == blob);
    let from = match (same.next(), same.next()) {
        (Some(_), Some(_)) => return Ok(Origin::Unclear),
        (Some((_, name)), None) => std::str::from_utf8(name).ok().map(str::to_string),
        (None, _) => match similar_origin(repo_root, sha, path)? {
            Some(from) if from == "/dev/null" => return Ok(Origin::New),
            from => from.and_then(|f| f.strip_prefix("a/").map(str::to_string)),
        },
    };
    let Some(from) = from else {
        return Ok(Origin::Unclear);
    };
    let hunks = hunks_in(&diff(
        repo_root,
        &[&format!("{parent}:{from}"), &format!("{sha}:{path}")],
    )?);
    Ok(Origin::Renamed { from, hunks })
}

/// The old side of the whole file's history at `sha`, as git's own rename
/// detection sees it: `a/<name>` or `/dev/null`. `None` when git does not
/// begin with this commit.
fn similar_origin(repo_root: &Path, sha: &str, path: &str) -> Result<Option<String>> {
    let whole = format!("-L1,:{path}");
    let out = user_git(
        repo_root,
        [
            "-c",
            "core.quotePath=false",
            "log",
            "-n1",
            "--format=%H",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            &whole,
            sha,
        ],
    )
    .output();
    let out = succeed(out.map_err(TimelineError::Spawn)?)?;
    let mut lines = out.split(|&b| b == b'\n');
    if lines.next() != Some(sha.as_bytes()) {
        return Ok(None);
    }
    // A name with a space ends in a tab, one with a quote is quoted.
    Ok(lines
        .find_map(|l| l.strip_prefix(b"--- "))
        .and_then(|name| std::str::from_utf8(name).ok())
        .map(|name| name.trim_end_matches('\t').to_string()))
}

#[cfg(test)]
mod tests {
    use super::super::{line_timeline, DEFAULT_MAX_ENTRIES};
    use super::*;
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output();
        let out = out.expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// One branch tip of a generated history.
    #[derive(Clone)]
    struct Tip {
        mark: u32,
        name: &'static str,
        lines: Vec<String>,
    }

    /// Histories from a seed, written through `git fast-import`.
    struct History {
        seed: u64,
        stream: String,
        commits: u32,
    }

    impl History {
        fn pick(&mut self, below: usize) -> usize {
            // xorshift; the numbers only have to be the same every time.
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 7;
            self.seed ^= self.seed << 17;
            (self.seed % below as u64) as usize
        }

        /// Few different lines, so that hunks can fall in several places.
        fn fresh(&mut self, most: usize) -> Vec<String> {
            let count = 1 + self.pick(most);
            (0..count)
                .map(|_| format!("line {}", self.pick(12)))
                .collect()
        }

        fn edited(&mut self, lines: &[String]) -> Vec<String> {
            let mut lines = lines.to_vec();
            for _ in 0..1 + self.pick(3) {
                let at = self.pick(lines.len() + 1);
                let gone = match self.pick(5) {
                    0 | 1 => 0,
                    _ => (1 + self.pick(3)).min(lines.len() - at),
                };
                let new = match self.pick(5) {
                    0 if lines.len() > gone + 1 => Vec::new(),
                    _ => self.fresh(3),
                };
                drop(lines.splice(at..at + gone, new));
            }
            lines
        }

        fn commit(&mut self, parents: &[&Tip], name: &'static str, lines: Vec<String>) -> Tip {
            self.commits += 1;
            let mark = self.commits;
            let body = lines.join("\n") + "\n";
            let time = 1_700_000_000 + mark * 60;
            self.stream += &format!(
                "commit refs/heads/main\nmark :{mark}\ncommitter A <a@example.com> {time} +0000\n\
                 data <<END\nchange {mark}\nEND\n"
            );
            for (i, parent) in parents.iter().enumerate() {
                let word = if i == 0 { "from" } else { "merge" };
                self.stream += &format!("{word} :{}\n", parent.mark);
            }
            for parent in parents.iter().filter(|p| p.name != name) {
                self.stream += &format!("D {}\n", parent.name);
            }
            self.stream += &format!("M 100644 inline {name}\ndata {}\n{body}\n", body.len());
            Tip { mark, name, lines }
        }

        /// A file with side branches, merges of three kinds and renames.
        fn generate(seed: u64, dir: &Path) -> Tip {
            let mut h = History {
                seed,
                stream: String::new(),
                commits: 0,
            };
            let start = (0..20).map(|_| format!("line {}", h.pick(12))).collect();
            let mut head = h.commit(&[], "a.txt", start);
            let mut names = ["b.txt", "c c.txt"].into_iter();
            while h.commits < 40 {
                let roll = h.pick(10);
                if roll < 2 {
                    let mut side = head.clone();
                    for _ in 0..1 + h.pick(3) {
                        let lines = h.edited(&side.lines);
                        side = h.commit(&[&side], side.name, lines);
                    }
                    for _ in 0..h.pick(3) {
                        let lines = h.edited(&head.lines);
                        head = h.commit(&[&head], head.name, lines);
                    }
                    let lines = match h.pick(3) {
                        0 => head.lines.clone(),
                        1 => side.lines.clone(),
                        _ => h.edited(&head.lines),
                    };
                    head = h.commit(&[&head, &side], head.name, lines);
                } else if let Some(name) = (roll == 2).then(|| names.next()).flatten() {
                    let lines = match h.pick(2) {
                        0 => head.lines.clone(),
                        _ => h.edited(&head.lines),
                    };
                    head = h.commit(&[&head], name, lines);
                } else {
                    let lines = h.edited(&head.lines);
                    head = h.commit(&[&head], head.name, lines);
                }
            }
            git(dir, &["init", "-q", "-b", "main"]);
            let mut import = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["fast-import", "--quiet"])
                .stdin(Stdio::piped())
                .spawn()
                .expect("git fast-import runs");
            let mut stdin = import.stdin.take().expect("piped");
            stdin.write_all(h.stream.as_bytes()).expect("stream");
            drop(stdin);
            assert!(import.wait().expect("git fast-import ends").success());
            git(dir, &["reset", "-q", "--hard"]);
            head
        }
    }

    fn sorted(entries: impl IntoIterator<Item = TimelineEntry>) -> Vec<TimelineEntry> {
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort_by(|a, b| a.sha.cmp(&b.sha));
        entries
    }

    #[test]
    fn every_line_has_the_history_git_gives_it() {
        for seed in 1..=6 {
            let tmp = tempfile::tempdir().unwrap();
            let head = History::generate(seed, tmp.path());
            let lines: Vec<u32> = (1..=head.lines.len() as u32).collect();
            let ours = line_timelines(tmp.path(), head.name, &lines, 1000).unwrap();
            for (&line, ours) in lines.iter().zip(ours) {
                let gits = line_timeline(tmp.path(), head.name, line, 1000).unwrap();
                assert_eq!(
                    sorted(ours.iter().map(|e| (**e).clone())),
                    sorted(gits),
                    "history {seed}, line {line} of {}",
                    head.name
                );
            }
        }
    }

    /// A line that has an uncommitted line above it is not at its place of
    /// `HEAD` any more, and may be below the last line `HEAD` has.
    #[test]
    fn a_line_moved_by_an_uncommitted_edit_keeps_its_own_history() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.name", "A"]);
        git(dir, &["config", "user.email", "a@example.com"]);
        for (text, message) in [("one\ntwo\n", "both"), ("one\nTWO\n", "second")] {
            std::fs::write(dir.join("f.txt"), text).unwrap();
            git(dir, &["add", "-A"]);
            git(dir, &["commit", "-q", "-m", message]);
        }
        std::fs::write(dir.join("f.txt"), "new\nnew\nnew\none\nTWO\n").unwrap();

        let ours = line_timelines(dir, "f.txt", &[4, 5, 1], DEFAULT_MAX_ENTRIES).unwrap();
        let subjects: Vec<Vec<&str>> = ours
            .iter()
            .map(|line| line.iter().map(|e| e.subject.as_str()).collect())
            .collect();
        assert_eq!(subjects, [vec!["both"], vec!["second", "both"], vec![]]);
    }

    #[test]
    fn a_line_stops_at_the_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.name", "A"]);
        git(dir, &["config", "user.email", "a@example.com"]);
        for i in 0..5 {
            std::fs::write(dir.join("f.txt"), format!("version {i}\n")).unwrap();
            git(dir, &["add", "-A"]);
            git(dir, &["commit", "-q", "-m", &format!("commit {i}")]);
        }
        let ours = line_timelines(dir, "f.txt", &[1], 2).unwrap();
        let gits = line_timeline(dir, "f.txt", 1, 2).unwrap();
        assert_eq!(ours[0].len(), 2);
        assert!(ours[0].iter().map(|e| &**e).eq(&gits), "{ours:?} {gits:?}");
    }
}
