//! The projects the operator works on, each ready for a new session: what the
//! launcher offers first (`GET /api/term-starts`).
//!
//! It answers where a new session usually starts, and with [`main_folders`] which
//! folder a project has (for [`super::project_corpora`]). It is made
//! from the newest captures, filters on the number of user turns and orders by
//! when sessions started. That is for launching and for offering a corpus only: no
//! search, recall or list of sessions reads it (invariant #11).
//!
//! Pure: the clock, the project rule and the launchable tools are the caller's.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use super::projects::{same_folder_name, ProjectFacts, ProjectRule};

/// The window whose starts are counted.
pub const RECENT_SECS: i64 = 30 * 86_400;
/// Most projects one answer has.
pub const MAX_PROJECTS: usize = 200;
/// How the prompt of a session starts that another agent asked for.
pub(super) const DISPATCHED: &str = "[kb-dispatch ";

/// One newest capture as this list reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartRow {
    /// The whole session: the first part of a chain, else the session itself.
    pub session_id: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub harness: String,
    pub cwd: String,
    pub project_key: Option<String>,
    pub repo_root: Option<String>,
    pub project_slug: Option<String>,
    pub model: Option<String>,
    pub title: Option<String>,
    pub first_user_prompt: Option<String>,
}

impl StartRow {
    pub(super) fn facts(&self) -> ProjectFacts<'_> {
        ProjectFacts {
            key: self.project_key.as_deref(),
            repo_root: self.repo_root.as_deref(),
            cwd: Some(&self.cwd),
            slug: self.project_slug.as_deref(),
        }
    }

    /// The folder of its working copy: the repository's before a folder in it.
    pub(super) fn root(&self) -> &str {
        let root = self.repo_root.as_deref();
        trimmed(root.filter(|r| r.starts_with('/')).unwrap_or(&self.cwd))
    }
}

/// The session of a project that was active last. The texts are as captured:
/// scrub them before they leave the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastSession {
    pub session_id: String,
    pub title: Option<String>,
    pub first_user_prompt: Option<String>,
    pub harness: String,
    pub cwd: String,
    pub active_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartProject {
    pub id: String,
    pub name: String,
    pub cwd: String,
    /// The tool to start: always one of the launchable ones.
    pub harness: String,
    pub recent_starts: u32,
    pub last_start_at: i64,
    pub last: LastSession,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Starts {
    pub projects: Vec<StartProject>,
    /// For each launchable tool the model of the newest session that names one.
    pub models: BTreeMap<String, String>,
    /// The launchable tool of the newest session of all.
    pub last_harness: Option<String>,
}

const SCRATCH_ROOTS: &[&str] = &[
    "/tmp",
    "/var/tmp",
    "/private/tmp",
    "/private/var/folders",
    "/var/folders",
    "/dev/shm",
    "/run/user",
];
const SCRATCH_PARTS: &[&str] = &[
    "tmp",
    "temp",
    "scratch",
    "worktrees",
    ".worktrees",
    ".cache",
];
const SCRATCH_PREFIXES: &[&str] = &["tmp-", "tmp.", ".tmp"];

/// A folder for a while: a temporary one, or one where agents keep their
/// working copies. Nobody starts a session there by hand.
pub fn is_scratch(folder: &str) -> bool {
    let under_a_root = SCRATCH_ROOTS.iter().any(|root| {
        let rest = folder.strip_prefix(*root);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    });
    under_a_root
        || folder.split('/').any(|part| {
            let part = part.to_ascii_lowercase();
            SCRATCH_PARTS.contains(&part.as_str())
                || SCRATCH_PREFIXES.iter().any(|p| part.starts_with(*p))
        })
}

/// The folder of a session as if it ran in the main folder of its project, when it
/// ran in a separate copy that kb made: `/w/.worktrees/garden/login/web` is
/// `/w/garden/web`, with `/w/garden` as the main folder. That a folder looks like
/// one is not enough, since agents keep their copies in folders of that name too:
/// the project the session was saved under is called like the folder.
fn of_own_copy(row: &StartRow) -> Option<(String, String)> {
    let (beside, rest) = row.root().split_once("/.worktrees/")?;
    let mut parts = rest.split('/');
    let (project, copy) = (parts.next()?, parts.next()?);
    let known = same_folder_name(project, row.project_slug.as_deref()?);
    // The repository's own folder ends there; without one, any folder in the copy.
    let whole = parts.next().is_none() || row.repo_root.is_none();
    if !known || copy.is_empty() || !whole {
        return None;
    }
    let main = format!("{beside}/{project}");
    let top = format!("{beside}/.worktrees/{project}/{copy}");
    let inside = row.cwd.strip_prefix(&top)?;
    let there = format!("{main}{inside}");
    Some((main, there))
}

/// Somebody works there: no scratch folder, or a separate copy that kb made of one
/// that is none.
fn is_worked_in(row: &StartRow) -> bool {
    !is_scratch(&row.cwd) || of_own_copy(row).is_some_and(|(_, there)| !is_scratch(&there))
}

fn trimmed(folder: &str) -> &str {
    match folder.trim_end_matches('/') {
        "" => "/",
        rest => rest,
    }
}

/// One session, put together from its parts.
struct Session<'a> {
    started_at: i64,
    active_at: i64,
    /// Its part that started first, and the one that started last.
    first: &'a StartRow,
    newest: &'a StartRow,
}

impl<'a> Session<'a> {
    fn of(row: &'a StartRow) -> Self {
        Session {
            started_at: row.started_at,
            // A capture can end before it starts.
            active_at: row.ended_at.max(row.started_at),
            first: row,
            newest: row,
        }
    }

    fn add(&mut self, row: &'a StartRow) {
        let part = Self::of(row);
        if part.started_at < self.first.started_at {
            self.first = row;
        }
        if part.started_at > self.newest.started_at {
            self.newest = row;
        }
        self.started_at = self.started_at.min(part.started_at);
        self.active_at = self.active_at.max(part.active_at);
    }

    fn dispatched(&self) -> bool {
        let prompt = self.first.first_user_prompt.as_deref();
        prompt.is_some_and(|p| p.trim_start().starts_with(DISPATCHED))
    }

    fn last(&self) -> LastSession {
        let title = |row: &StartRow| row.title.clone().filter(|t| !t.trim().is_empty());
        LastSession {
            session_id: self.newest.session_id.clone(),
            title: title(self.newest).or_else(|| title(self.first)),
            first_user_prompt: self.first.first_user_prompt.clone(),
            harness: self.newest.harness.clone(),
            cwd: self.newest.cwd.clone(),
            active_at: self.active_at,
        }
    }
}

/// The sessions of one project, or of the projects that share a folder, the
/// newest first.
struct Group<'a> {
    id: String,
    name: String,
    cwd: String,
    sessions: Vec<&'a Session<'a>>,
}

impl Group<'_> {
    fn newest_start(&self) -> i64 {
        self.sessions.first().map_or(i64::MIN, |s| s.started_at)
    }

    /// Named like its folder.
    fn well_named(&self) -> bool {
        same_folder_name(&self.cwd, &self.name)
    }
}

/// The main folder of a project whose sessions are `newest_first`: that of the
/// newest one that ran in no working copy, else the one a separate copy of kb's was
/// made of, else where the newest one ran.
fn main_folder(rule: &ProjectRule, newest_first: &[&Session<'_>]) -> String {
    let mut roots = newest_first.iter().map(|s| s.newest);
    let main = roots.find(|r| rule.other_folder(r.facts()).is_none() && !is_scratch(r.root()));
    if let Some(row) = main {
        return row.root().to_string();
    }
    let mut copies = newest_first.iter().filter_map(|s| of_own_copy(s.newest));
    if let Some((main, _)) = copies.next() {
        return main;
    }
    let newest = newest_first.first();
    newest.map_or("/", |s| trimmed(&s.newest.cwd)).to_string()
}

/// Put the rows of every corpus together.
pub fn compose<'a>(
    rows: impl Iterator<Item = &'a StartRow>,
    now: i64,
    launchable: &[&str],
    rule: &ProjectRule,
) -> Starts {
    let mut by_id: BTreeMap<&str, Session<'a>> = BTreeMap::new();
    for row in rows.filter(|r| r.cwd.starts_with('/') && is_worked_in(r)) {
        by_id
            .entry(&row.session_id)
            .and_modify(|s| s.add(row))
            .or_insert_with(|| Session::of(row));
    }
    let mut sessions: Vec<Session<'a>> = by_id.into_values().collect();
    sessions.retain(|s| !s.dispatched());
    // Stable over id order: two alike keep one order from read to read.
    sessions.sort_by_key(|s| Reverse(s.started_at));

    let starts_in = |s: &Session<'a>| -> Option<&'a str> { launchable_of(launchable, s) };
    let mut models = BTreeMap::new();
    for s in &sessions {
        let named = s.newest.model.as_deref();
        let named = named.filter(|m| m.starts_with(|c: char| c.is_ascii_alphanumeric()));
        if let (Some(tool), Some(model)) = (starts_in(s), named) {
            models
                .entry(tool.to_string())
                .or_insert_with(|| model.to_string());
        }
    }
    let last_harness = sessions.iter().find_map(starts_in);

    let mut at: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<Group<'_>> = Vec::new();
    for s in &sessions {
        let Some(project) = rule.project_of(s.newest.facts()) else {
            continue;
        };
        let i = *at.entry(project.id.clone()).or_insert_with(|| {
            groups.push(Group {
                id: project.id,
                name: project.label,
                cwd: String::new(),
                sessions: Vec::new(),
            });
            groups.len() - 1
        });
        groups[i].sessions.push(s);
    }
    for g in &mut groups {
        g.cwd = main_folder(rule, &g.sessions);
    }

    let mut projects: Vec<StartProject> = one_per_folder(groups)
        .into_iter()
        .filter_map(|g| project_of(g, now, launchable, last_harness))
        .collect();
    projects.sort_by(|a, b| {
        (b.recent_starts, b.last_start_at)
            .cmp(&(a.recent_starts, a.last_start_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    projects.truncate(MAX_PROJECTS);
    Starts {
        projects,
        models,
        last_harness: last_harness.map(str::to_string),
    }
}

/// A project of the sessions and the folder it is worked on in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainFolder {
    pub id: String,
    pub label: String,
    pub folder: String,
}

/// The main folder of each project, found as [`compose`] finds it.
pub fn main_folders<'a>(
    rows: impl Iterator<Item = &'a StartRow>,
    rule: &ProjectRule,
) -> Vec<MainFolder> {
    // `compose` leaves a project out when it has no tool to start. Which tool
    // does not matter here, so one name stands for all of them.
    let starts = compose(rows, 0, &[""], rule);
    let folder = |p: StartProject| MainFolder {
        id: p.id,
        label: p.name,
        folder: p.cwd,
    };
    starts.projects.into_iter().map(folder).collect()
}

/// The tool of a session, when a terminal can start in it.
fn launchable_of<'t>(launchable: &[&str], s: &Session<'t>) -> Option<&'t str> {
    let tool = s.newest.harness.as_str();
    launchable.contains(&tool).then_some(tool)
}

/// Two projects in one folder are one, under the name that is the folder's,
/// else the name of the one that was started last.
fn one_per_folder(groups: Vec<Group<'_>>) -> Vec<Group<'_>> {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Group<'_>> = Vec::new();
    for mut g in groups {
        let Some(&i) = at.get(&g.cwd) else {
            at.insert(g.cwd.clone(), out.len());
            out.push(g);
            continue;
        };
        let held = &mut out[i];
        let rank = |g: &Group<'_>| (g.well_named(), g.newest_start());
        if rank(&g) > rank(&*held) {
            std::mem::swap(held, &mut g);
        }
        held.sessions.append(&mut g.sessions);
        held.sessions.sort_by_key(|s| Reverse(s.started_at));
    }
    out
}

fn project_of(
    g: Group<'_>,
    now: i64,
    launchable: &[&str],
    last_harness: Option<&str>,
) -> Option<StartProject> {
    let newest_start = g.sessions.first()?.started_at;
    let tools = g
        .sessions
        .iter()
        .filter_map(|s| launchable_of(launchable, s));
    let last_two: Vec<&str> = tools.take(2).collect();
    // They agree, or there is one alone: that is this project's tool.
    let own = last_two
        .first()
        .filter(|t| last_two.iter().all(|x| x == *t));
    let harness = own
        .copied()
        .or(last_harness)
        .or_else(|| launchable.first().copied())?
        .to_string();
    let recent = g
        .sessions
        .iter()
        .filter(|s| s.started_at >= now - RECENT_SECS);
    let recent_starts = u32::try_from(recent.count()).unwrap_or(u32::MAX);
    // The first of equals, which is the one that started last.
    let last = g
        .sessions
        .iter()
        .min_by_key(|s| Reverse(s.active_at))?
        .last();
    Some(StartProject {
        id: g.id,
        name: g.name,
        cwd: g.cwd,
        harness,
        recent_starts,
        last_start_at: newest_start,
        last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;
    const TOOLS: [&str; 5] = ["claude", "codex", "opencode", "grok", "omp"];

    /// A session in `/w/<slug>`, started `days` ago.
    fn row(id: &str, slug: &str, harness: &str, days: i64) -> StartRow {
        StartRow {
            session_id: id.into(),
            started_at: NOW - days * DAY,
            ended_at: NOW - days * DAY + 600,
            harness: harness.into(),
            cwd: format!("/w/{slug}"),
            project_key: Some(format!("-w-{slug}")),
            repo_root: Some(format!("/w/{slug}")),
            project_slug: Some(slug.into()),
            title: Some(format!("title {id}")),
            ..StartRow::default()
        }
    }

    fn starts(rows: &[StartRow]) -> Starts {
        compose(rows.iter(), NOW, &TOOLS, &ProjectRule::default())
    }

    fn names(s: &Starts) -> Vec<&str> {
        s.projects.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn scratch_folders_are_known_by_their_root_and_by_a_part_of_the_path() {
        for scratch in [
            "/tmp",
            "/tmp/x",
            "/var/tmp/x",
            "/private/tmp/x",
            "/private/var/folders/a/b",
            "/dev/shm/x",
            "/run/user/1000/x",
            "/w/tmp/x",
            "/w/Temp",
            "/w/scratch/x",
            "/w/garden/worktrees/a",
            "/w/garden/.worktrees/a",
            "/h/.cache/x",
            "/h/tmp-tests/garden",
            "/h/tmp.a1b2/x",
            "/h/.tmpA1/x",
        ] {
            assert!(is_scratch(scratch), "{scratch}");
        }
        for kept in [
            "/",
            "/w/garden",
            "/w/tmpl",
            "/w/attempts",
            "/w/template",
            "/tmpfiles",
            "/w/scratchpad",
            "/run/users",
        ] {
            assert!(!is_scratch(kept), "{kept}");
        }
    }

    #[test]
    fn a_working_copy_counts_to_its_project_and_the_main_folder_is_offered() {
        let copy = StartRow {
            cwd: "/copies/garden-fix".into(),
            repo_root: Some("/copies/garden-fix".into()),
            project_key: Some("-copies-garden-fix".into()),
            ..row("s-copy", "garden", "omp", 1)
        };
        let inside = StartRow {
            cwd: "/w/garden/web".into(),
            ..row("s-in", "garden", "omp", 2)
        };
        let got = starts(&[copy.clone(), inside, row("s-main", "garden", "omp", 9)]);
        assert_eq!(names(&got), ["garden"]);
        let p = &got.projects[0];
        assert_eq!((p.cwd.as_str(), p.recent_starts), ("/w/garden", 3));
        // Going on happens where that session ran.
        assert_eq!(p.last.cwd, "/copies/garden-fix");
        // Nothing else is known: the copy is what there is.
        assert_eq!(starts(&[copy]).projects[0].cwd, "/copies/garden-fix");
    }

    #[test]
    fn a_separate_copy_that_kb_made_counts_to_its_project() {
        let at = |id: &str, root: &str, cwd: &str, days: i64| StartRow {
            cwd: cwd.into(),
            repo_root: Some(root.into()),
            project_key: Some(root.replace('/', "-")),
            ..row(id, "garden", "omp", days)
        };
        let top = "/w/.worktrees/garden/login";
        let copy = at("s-copy", top, "/w/.worktrees/garden/login/web", 1);
        // The project is offered in its main folder, going on happens in the copy.
        let got = starts(std::slice::from_ref(&copy));
        assert_eq!(names(&got), ["garden"]);
        assert_eq!(got.projects[0].cwd, "/w/garden");
        assert_eq!(got.projects[0].last.cwd, copy.cwd);
        let both = starts(&[copy, row("s-main", "garden", "omp", 9)]);
        assert_eq!(names(&both), ["garden"]);
        assert_eq!(both.projects[0].recent_starts, 2);
        assert_eq!(both.projects[0].cwd, "/w/garden");
        // The copies that agents keep stay out, and so does one of a scratch folder.
        for (root, cwd) in [
            ("/w/garden/.worktrees/a", "/w/garden/.worktrees/a/src"),
            ("/w/.worktrees/login", "/w/.worktrees/login"),
            ("/w/.worktrees/kitchen/a", "/w/.worktrees/kitchen/a"),
            ("/tmp/.worktrees/garden/a", "/tmp/.worktrees/garden/a"),
            (top, "/w/.worktrees/garden/login/tmp/x"),
        ] {
            assert_eq!(names(&starts(&[at("s", root, cwd, 1)])), [""; 0], "{cwd}");
        }
    }

    #[test]
    fn scratch_and_dispatched_sessions_are_not_offered() {
        let temp = StartRow {
            cwd: "/tmp/try".into(),
            repo_root: None,
            ..row("s-tmp", "try", "claude", 0)
        };
        let asked = |id: &str, prompt: &str| StartRow {
            first_user_prompt: Some(prompt.into()),
            ..row(id, "kitchen", "omp", 0)
        };
        let sent = asked("s-sent", "  [kb-dispatch d-1 from a]\nlook at it");
        let own = StartRow {
            first_user_prompt: Some("what does [kb-dispatch d-1] mean".into()),
            ..row("s-own", "garden", "claude", 3)
        };
        // Of a chain, the first part says who asked.
        let chain = [
            StartRow {
                started_at: NOW - 50,
                ..asked("s-chain", "[kb-dispatch d-2 from a] go")
            },
            StartRow {
                started_at: NOW - 10,
                ..asked("s-chain", "and now the rest")
            },
        ];
        let mut rows = vec![temp, sent, own];
        rows.extend(chain);
        let got = starts(&rows);
        assert_eq!(names(&got), ["garden"]);
        assert_eq!(got.last_harness.as_deref(), Some("claude"));
    }

    #[test]
    fn the_parts_of_a_long_session_are_one_start() {
        let part = |start: i64, end: i64, prompt: &str| StartRow {
            started_at: start,
            ended_at: end,
            first_user_prompt: Some(prompt.into()),
            title: None,
            ..row("s-long", "garden", "omp", 0)
        };
        let got = starts(&[
            part(NOW - 100, NOW - 900, "and the second part"),
            part(NOW - 5_000, NOW - 4_000, "plan the beds"),
        ]);
        let p = &got.projects[0];
        assert_eq!((p.recent_starts, p.last_start_at), (1, NOW - 5_000));
        // An end before its start does no harm.
        assert_eq!(p.last.active_at, NOW - 100);
        assert_eq!(p.last.first_user_prompt.as_deref(), Some("plan the beds"));
    }

    #[test]
    fn the_tool_is_that_of_the_last_two_sessions_else_the_last_one_used_anywhere() {
        let tool = |rows: &[StartRow]| {
            let got = starts(rows);
            let p = got.projects.iter().find(|p| p.name == "garden").unwrap();
            p.harness.clone()
        };
        let agree = [
            row("a", "garden", "omp", 3),
            row("b", "garden", "omp", 4),
            row("c", "garden", "claude", 5),
            row("d", "kitchen", "claude", 1),
        ];
        assert_eq!(tool(&agree), "omp");
        let both = [
            row("a", "garden", "omp", 3),
            row("b", "garden", "claude", 4),
            row("c", "garden", "omp", 5),
            row("d", "kitchen", "claude", 1),
        ];
        assert_eq!(tool(&both), "claude");
        // One session alone does not disagree with itself.
        let one = [
            row("a", "garden", "omp", 3),
            row("d", "kitchen", "claude", 1),
        ];
        assert_eq!(tool(&one), "omp");
        // A tool no terminal starts in does not count.
        let odd = [
            row("a", "garden", "kimi", 1),
            row("b", "garden", "claude", 2),
            row("c", "garden", "claude", 3),
            row("d", "kitchen", "kimi", 0),
        ];
        assert_eq!(tool(&odd), "claude");
        assert_eq!(starts(&odd).last_harness.as_deref(), Some("claude"));
        assert_eq!(tool(&[row("a", "garden", "kimi", 1)]), "claude");
    }

    #[test]
    fn the_model_is_the_newest_one_of_each_tool() {
        let on = |id: &str, tool: &str, days: i64, model: Option<&str>| StartRow {
            model: model.map(str::to_string),
            ..row(id, "garden", tool, days)
        };
        let got = starts(&[
            on("a", "omp", 1, None),
            on("b", "omp", 2, Some("luna")),
            on("c", "omp", 3, Some("sol")),
            on("d", "claude", 1, Some("<synthetic>")),
            on("e", "claude", 2, Some("opus-x")),
            on("f", "kimi", 0, Some("k")),
        ]);
        let want = [("claude", "opus-x"), ("omp", "luna")];
        let want = want.map(|(t, m)| (t.to_string(), m.to_string()));
        assert_eq!(got.models, BTreeMap::from(want));
    }

    #[test]
    fn the_most_started_of_the_last_thirty_days_is_first_then_the_newest() {
        let rows = [
            row("a", "attic", "omp", 1),
            row("g1", "garden", "omp", 5),
            row("g2", "garden", "claude", 6),
            row("k", "kitchen", "omp", 3),
            // Three, but too long ago to count.
            row("o1", "old", "omp", 40),
            row("o2", "old", "omp", 41),
            row("o3", "old", "omp", 42),
            row("p", "porch", "omp", 39),
        ];
        let got = starts(&rows);
        let order = ["garden", "attic", "kitchen", "porch", "old"];
        assert_eq!(names(&got), order);
        let counts: Vec<u32> = got.projects.iter().map(|p| p.recent_starts).collect();
        assert_eq!(counts, [2, 1, 1, 0, 0]);
        let mut turned = rows.to_vec();
        turned.reverse();
        assert_eq!(starts(&turned), got, "the order of the rows says nothing");
        // Two alike: by id.
        let alike = [row("y", "b", "omp", 1), row("x", "a", "omp", 1)];
        assert_eq!(names(&starts(&alike)), ["a", "b"]);
    }

    #[test]
    fn two_projects_in_one_folder_are_one_with_the_name_of_the_folder() {
        let moved = StartRow {
            project_slug: Some("old-name".into()),
            ..row("a", "garden", "omp", 1)
        };
        let got = starts(&[moved.clone(), row("b", "garden", "omp", 2)]);
        assert_eq!(names(&got), ["garden"]);
        assert_eq!(got.projects[0].recent_starts, 2);
        assert_eq!(got.projects[0].last.session_id, "a");
        // Neither is called like it: the newer one names it.
        let other = StartRow {
            project_slug: Some("older-name".into()),
            ..row("b", "garden", "omp", 2)
        };
        assert_eq!(names(&starts(&[other, moved])), ["old-name"]);
    }

    #[test]
    fn the_last_one_is_the_one_that_was_active_last() {
        let long = StartRow {
            ended_at: NOW - 60,
            ..row("long", "garden", "claude", 6)
        };
        let got = starts(&[row("short", "garden", "omp", 2), long]);
        let last = &got.projects[0].last;
        assert_eq!(
            (last.session_id.as_str(), last.active_at),
            ("long", NOW - 60)
        );
        assert_eq!(last.title.as_deref(), Some("title long"));
        assert_eq!(starts(&[]), Starts::default());
    }
}
