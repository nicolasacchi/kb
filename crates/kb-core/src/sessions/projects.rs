//! Which project a session is: ONE rule for every list that shows, groups,
//! counts or filters by project.
//!
//! 1. a declared project (`[projects.*]`) whose roots cover the session's
//!    repository root, else its working directory;
//! 2. else the slug its capture stored: the name of the repository's MAIN
//!    checkout, so every working copy (`git worktree`) counts to its
//!    repository. A capture without one takes the slug of the newest capture
//!    of the same derived key, else of the same directory;
//! 3. else the derived key (`sessions.rs`'s `derive_project`): the folder.
//!
//! The rule is READ-TIME only. Nothing here is stored and derivation knows
//! nothing of it: a `kb reindex` writes the same rows whatever the registry
//! says, and a changed registry takes effect on the next request.
//!
//! [`ProjectRule::project_of`] names the project of one session.
//! [`ProjectRule::filter`] answers `?project=`: it keeps exactly the sessions
//! the rule gives that id, plus those whose derived key IS the value, which is
//! what a link from before the rule asks for. Its two forms, `matches` and the
//! SQL predicate, stand side by side and must agree.
//!
//! Two repositories with the same folder name are one project here, as they
//! are one `memory-<slug>` corpus.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

/// One declared `[projects.<id>]` entry (designs/projects.md P3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDef {
    /// The TOML key (`[projects.kb]` → `"kb"`) — stable, operator-chosen.
    pub id: String,
    pub label: String,
    /// Absolute path prefixes. Every root matches its own subtree (a
    /// declared root ALWAYS covers everything under it — a bare prefix and a
    /// `/*`-suffixed "glob" root are handled identically here: the trailing
    /// `/*` is accepted on input and stripped at install time, since
    /// prefix-matching a directory already covers every path beneath it).
    /// Simplification vs. the design's literal glob language — documented in
    /// the W3 build report.
    pub roots: Vec<String>,
    pub kb: Option<String>,
    pub code_url: Option<String>,
    pub code_repo: Option<String>,
}

impl ProjectDef {
    fn covers(&self, path: &str) -> bool {
        self.roots.iter().any(|r| root_matches(r, path))
    }
}

/// Process-global project registry, installed once at daemon startup (and
/// re-installed on a config-reload restart, invariant #13) from
/// `[projects.*]`. Empty by default — a fresh daemon / test resolves nothing,
/// which degrades to auto-projects everywhere (P1's "empty-registry cold
/// start" — zero config still gives a useful projects home via basenames).
static PROJECT_REGISTRY: RwLock<Option<Arc<Vec<ProjectDef>>>> = RwLock::new(None);

/// Install the daemon's project registry. Order is preserved from the input
/// (the caller sorts — kb-server installs in config-key (BTreeMap) order,
/// the same deterministic-but-not-literally-declaration-order convention
/// `[kb.*]` already uses) — first match wins on ambiguity.
pub fn set_project_registry(defs: Vec<ProjectDef>) {
    *PROJECT_REGISTRY.write().unwrap_or_else(|e| e.into_inner()) = Some(normalized(defs));
}

/// The current registry (cheap `Arc` clone). Empty when unset.
pub fn project_registry() -> Arc<Vec<ProjectDef>> {
    PROJECT_REGISTRY
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

fn normalized(defs: Vec<ProjectDef>) -> Arc<Vec<ProjectDef>> {
    let defs = defs.into_iter().map(|mut d| {
        d.roots = d.roots.iter().map(|r| normalize_root(r)).collect();
        d
    });
    Arc::new(defs.collect())
}

/// Strip a trailing `/*` glob suffix (and any trailing slash), so every root
/// is stored as a bare absolute-path prefix.
fn normalize_root(root: &str) -> String {
    root.trim_end_matches("/*")
        .trim_end_matches('/')
        .to_string()
}

/// True when `candidate` is `root` itself or lives under it. Prefix-only
/// (see [`ProjectDef::roots`] doc — subtree coverage is inherent to a
/// directory prefix, so the "glob" distinction from the design doc collapses
/// to this one predicate).
fn root_matches(root: &str, candidate: &str) -> bool {
    let rest = candidate.strip_prefix(root).filter(|_| !root.is_empty());
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn said(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
}

/// A slug without a letter or a digit names nothing. [`ProjectFilter::sql`]
/// says the same as `GLOB '*[a-z0-9]*'`.
fn is_name(slug: &str) -> bool {
    slug.bytes()
        .any(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// The last segment of a path.
fn folder_of(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether a folder and a project carry one name: a slug is the folder in
/// lower case with a `-` for every other character.
fn same_name(folder: &str, name: &str) -> bool {
    fn plain(s: &str) -> impl Iterator<Item = char> + '_ {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
    }
    plain(folder).eq(plain(name))
}

/// Whether the folder at `path` is called like the project `name`.
pub(super) fn same_folder_name(path: &str, name: &str) -> bool {
    same_name(folder_of(path), name)
}

/// What a session row knows about its project, as stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProjectFacts<'a> {
    pub key: Option<&'a str>,
    pub repo_root: Option<&'a str>,
    pub cwd: Option<&'a str>,
    pub slug: Option<&'a str>,
}

impl<'a> ProjectFacts<'a> {
    /// The derived key, or the directory of a row that has none yet.
    pub fn raw_key(self) -> Option<&'a str> {
        said(self.key.or(self.cwd))
    }

    /// Where the session was at work: a confirmed repository root before the
    /// directory.
    fn root(self) -> Option<&'a str> {
        said(self.repo_root).or(said(self.cwd))
    }

    /// The project as it was before working copies counted to their
    /// repository: the derived key, labelled by its folder.
    pub fn by_key(self) -> Option<ProjectIdentity> {
        let key = self.raw_key()?;
        Some(ProjectIdentity {
            id: key.to_string(),
            label: folder_of(self.root().unwrap_or(key)).to_string(),
            source: "derived",
        })
    }
}

/// The project of a session as every list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectIdentity {
    /// What `?project=` accepts back.
    pub id: String,
    pub label: String,
    /// `"registry" | "derived"`.
    pub source: &'static str,
}

/// One combination of derived key, directory and slug among the captures of a
/// corpus, with its latest activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRow {
    pub key: Option<String>,
    pub cwd: Option<String>,
    pub slug: Option<String>,
    pub latest: i64,
}

/// The newest slug seen for a key or a directory, and when.
type Seen = (i64, String);

/// What the captures of one corpus say about slugs, so that a session without
/// one can take over another's.
#[derive(Debug, Default)]
pub struct CorpusProjects {
    by_key: HashMap<String, Seen>,
    by_cwd: HashMap<String, Seen>,
    /// `(key, cwd)` of the captures without a slug.
    without: HashSet<(String, String)>,
}

/// Later wins, then the first by name.
fn newer(a: &Seen, b: &Seen) -> Ordering {
    a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1))
}

fn newest<'a>(seen: impl Iterator<Item = &'a Seen>) -> Option<&'a str> {
    seen.max_by(|a, b| newer(a, b)).map(|s| s.1.as_str())
}

impl CorpusProjects {
    pub fn from_rows(rows: Vec<ProjectRow>) -> Self {
        fn note(seen: &mut HashMap<String, Seen>, at: String, slug: Seen) {
            let held = seen.get(&at);
            if !at.is_empty() && held.is_none_or(|h| newer(&slug, h).is_gt()) {
                seen.insert(at, slug);
            }
        }
        let mut out = CorpusProjects::default();
        for ProjectRow {
            key,
            cwd,
            slug,
            latest,
        } in rows
        {
            let (key, cwd) = (key.unwrap_or_default(), cwd.unwrap_or_default());
            match slug.filter(|s| is_name(s)) {
                Some(slug) => {
                    let folder = cwd.trim_end_matches('/').to_string();
                    note(&mut out.by_key, key, (latest, slug.clone()));
                    note(&mut out.by_cwd, folder, (latest, slug));
                }
                None => {
                    out.without.insert((key, cwd));
                }
            }
        }
        out
    }
}

/// Which step of the rule named the project.
enum Found<'a> {
    Declared(&'a ProjectDef),
    Slug(&'a str),
    Key(&'a str),
}

impl<'a> Found<'a> {
    fn id(&self) -> &'a str {
        match *self {
            Found::Declared(def) => &def.id,
            Found::Slug(id) | Found::Key(id) => id,
        }
    }
}

/// The rule with what it needs to know: the declared projects and the slugs of
/// the corpora. A cheap clone. The default knows neither.
#[derive(Debug, Clone, Default)]
pub struct ProjectRule {
    registry: Arc<Vec<ProjectDef>>,
    corpora: Vec<Arc<CorpusProjects>>,
}

impl ProjectRule {
    pub fn new(defs: Vec<ProjectDef>, corpora: Vec<Arc<CorpusProjects>>) -> Self {
        ProjectRule {
            registry: normalized(defs),
            corpora,
        }
    }

    /// The rule over the installed registry.
    pub fn installed(corpora: Vec<Arc<CorpusProjects>>) -> Self {
        ProjectRule {
            registry: project_registry(),
            corpora,
        }
    }

    /// The declared project with this id.
    pub fn declared(&self, id: &str) -> Option<&ProjectDef> {
        self.registry.iter().find(|d| d.id == id)
    }

    fn resolve<'a>(&'a self, facts: ProjectFacts<'a>) -> Option<Found<'a>> {
        let root = facts.root();
        let declared = root.and_then(|root| self.registry.iter().find(|d| d.covers(root)));
        if let Some(def) = declared {
            return Some(Found::Declared(def));
        }
        if let Some(slug) = self.slug_of(facts) {
            // A working copy outside the declared roots, of a repository that
            // is declared under its own name.
            return Some(
                self.declared(slug)
                    .map_or(Found::Slug(slug), Found::Declared),
            );
        }
        facts.raw_key().map(Found::Key)
    }

    /// The project of a session. `None`: nothing about it is known.
    pub fn project_of(&self, facts: ProjectFacts<'_>) -> Option<ProjectIdentity> {
        match self.resolve(facts)? {
            Found::Declared(def) => Some(ProjectIdentity {
                id: def.id.clone(),
                label: def.label.clone(),
                source: "registry",
            }),
            Found::Slug(slug) => Some(ProjectIdentity {
                id: slug.to_string(),
                label: slug.to_string(),
                source: "derived",
            }),
            Found::Key(_) => facts.by_key(),
        }
    }

    /// The slug of a session: its own, else the one it takes over.
    pub fn slug_of<'a>(&'a self, facts: ProjectFacts<'a>) -> Option<&'a str> {
        let own = facts.slug.filter(|s| is_name(s));
        own.or_else(|| self.taken_over(facts.key, facts.cwd))
    }

    fn taken_over(&self, key: Option<&str>, cwd: Option<&str>) -> Option<&str> {
        let by_key =
            said(key).and_then(|key| newest(self.corpora.iter().filter_map(|c| c.by_key.get(key))));
        by_key.or_else(|| {
            let folder = said(cwd)?.trim_end_matches('/');
            newest(self.corpora.iter().filter_map(|c| c.by_cwd.get(folder)))
        })
    }

    /// The slug of a session that knows only its directory, one that runs and
    /// was never captured: what a capture made there would take over.
    pub fn slug_of_cwd(&self, cwd: &str) -> Option<&str> {
        let key = crate::session_bundle::project_key_of(cwd);
        self.taken_over(Some(&key), Some(cwd))
    }

    /// The folder a session ran in when it is not called like its project: the
    /// name of a working copy, which the project's name no longer says.
    pub fn other_folder<'a>(&self, facts: ProjectFacts<'a>) -> Option<&'a str> {
        let folder = said(facts.root().map(folder_of))?;
        let named = match self.resolve(facts)? {
            Found::Key(_) => true,
            Found::Slug(slug) => same_name(folder, slug),
            Found::Declared(def) => {
                let slug = self.slug_of(facts).unwrap_or_default();
                [def.id.as_str(), def.label.as_str(), slug]
                    .into_iter()
                    .any(|name| same_name(folder, name))
            }
        };
        (!named).then_some(folder)
    }

    /// What `?project=<id>` keeps. An empty value keeps everything.
    pub fn filter(&self, param: &str) -> ProjectFilter {
        let id = param.trim();
        if id.is_empty() {
            return ProjectFilter::default();
        }
        let without = self.corpora.iter().flat_map(|c| &c.without);
        let mut taking: Vec<String> = without
            .filter(|(key, cwd)| self.taken_over(Some(key), Some(cwd)) == Some(id))
            .map(|(key, cwd)| format!("{key}\u{1f}{cwd}"))
            .collect();
        taking.sort_unstable();
        taking.dedup();
        taking.truncate(MAX_TAKING);
        ProjectFilter(Some(Arc::new(Asked {
            id: id.to_string(),
            rule: self.clone(),
            taking,
        })))
    }
}

/// SQLite takes 32,766 values in one statement; the rest is for the others.
const MAX_TAKING: usize = 30_000;

/// The sessions one `?project=` value keeps. The default keeps every one.
#[derive(Debug, Clone, Default)]
pub struct ProjectFilter(Option<Arc<Asked>>);

#[derive(Debug)]
struct Asked {
    id: String,
    rule: ProjectRule,
    /// `key \u{1f} cwd` of the captures that take the slug `id` over.
    taking: Vec<String>,
}

impl ProjectFilter {
    /// No project was named, so every session is kept.
    pub fn keeps_all(&self) -> bool {
        self.0.is_none()
    }

    pub fn matches(&self, facts: ProjectFacts<'_>) -> bool {
        let Some(asked) = &self.0 else {
            return true;
        };
        let id = asked.id.as_str();
        let found = asked.rule.resolve(facts);
        facts.raw_key() == Some(id) || found.is_some_and(|f| f.id() == id)
    }

    /// [`Self::matches`] as a predicate over a `sessions` row, for a list that
    /// is cut by `LIMIT` or counted in SQL. `t` is the table's alias with its
    /// dot, or empty; `bind` stores one value and says its number. `None`: no
    /// filter.
    pub(crate) fn sql(&self, t: &str, bind: &mut dyn FnMut(&str) -> usize) -> Option<String> {
        let asked = self.0.as_ref()?;
        let id = bind(&asked.id);
        let mut any = vec![format!(
            "{t}project_key = ?{id} OR ({t}project_key IS NULL AND {t}cwd = ?{id})"
        )];

        // The first declared project that covers a session has it, so each one
        // counts only where none before it does.
        let root = format!("COALESCE(NULLIF({t}repo_root, ''), {t}cwd, '')");
        let mut before: Vec<String> = Vec::new();
        for def in asked.rule.registry.iter() {
            let roots = def.roots.iter().filter(|r| !r.is_empty());
            let covered: Vec<String> = roots
                .map(|r| {
                    let r = bind(r);
                    format!("{root} = ?{r} OR substr({root}, 1, length(?{r}) + 1) = ?{r} || '/'")
                })
                .collect();
            if covered.is_empty() {
                continue;
            }
            let covered = covered.join(" OR ");
            if def.id == asked.id {
                any.push(outside(&covered, &before));
            }
            before.push(covered);
        }

        if is_name(&asked.id) {
            let mut named = format!("{t}project_slug = ?{id}");
            if !asked.taking.is_empty() {
                let places: Vec<String> = asked
                    .taking
                    .iter()
                    .map(|place| format!("?{}", bind(place)))
                    .collect();
                named.push_str(&format!(
                    " OR (COALESCE({t}project_slug, '') NOT GLOB '*[a-z0-9]*' \
                     AND COALESCE({t}project_key, '') || char(31) || COALESCE({t}cwd, '') \
                     IN ({}))",
                    places.join(",")
                ));
            }
            any.push(outside(&named, &before));
        }
        Some(format!("(({}))", any.join(") OR (")))
    }
}

/// `what`, where none of `others` is.
fn outside(what: &str, others: &[String]) -> String {
    let mut sql = format!("({what})");
    for other in others {
        sql.push_str(&format!(" AND NOT ({other})"));
    }
    sql
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(id: &str, label: &str, roots: &[&str]) -> ProjectDef {
        ProjectDef {
            id: id.into(),
            label: label.into(),
            roots: roots.iter().map(|r| r.to_string()).collect(),
            kb: None,
            code_url: None,
            code_repo: None,
        }
    }

    fn seen(key: &str, cwd: &str, slug: Option<&str>, latest: i64) -> ProjectRow {
        ProjectRow {
            key: Some(key.into()),
            cwd: Some(cwd.into()),
            slug: slug.map(str::to_string),
            latest,
        }
    }

    fn corpus(rows: Vec<ProjectRow>) -> Arc<CorpusProjects> {
        Arc::new(CorpusProjects::from_rows(rows))
    }

    fn at<'a>(key: &'a str, cwd: &'a str) -> ProjectFacts<'a> {
        ProjectFacts {
            key: Some(key),
            cwd: Some(cwd),
            ..Default::default()
        }
    }

    fn with_slug<'a>(key: &'a str, cwd: &'a str, slug: &'a str) -> ProjectFacts<'a> {
        ProjectFacts {
            slug: Some(slug),
            ..at(key, cwd)
        }
    }

    fn named(rule: &ProjectRule, facts: ProjectFacts<'_>) -> (String, String, &'static str) {
        let p = rule.project_of(facts).expect("a project");
        (p.id, p.label, p.source)
    }

    fn owned(id: &str, label: &str, source: &'static str) -> (String, String, &'static str) {
        (id.into(), label.into(), source)
    }

    #[test]
    fn normalize_root_strips_trailing_glob_and_slash() {
        assert_eq!(normalize_root("/a/b/*"), "/a/b");
        assert_eq!(normalize_root("/a/b/"), "/a/b");
        assert_eq!(normalize_root("/a/b"), "/a/b");
    }

    #[test]
    fn root_matches_exact_and_subtree_not_sibling() {
        assert!(root_matches("/a/b", "/a/b"));
        assert!(root_matches("/a/b", "/a/b/c"));
        assert!(!root_matches("/a/b", "/a/bc"));
        assert!(!root_matches("/a/b", "/a/c"));
        assert!(!root_matches("", "/a"));
    }

    #[test]
    fn a_declared_project_is_first_then_the_slug_then_the_key() {
        let kb = def("kb", "The kb", &["/w/kb", "/w/copies/*"]);
        let rule = ProjectRule::new(vec![kb], vec![]);
        // The repository counts before the directory.
        let mut facts = with_slug("-w-kb", "/elsewhere", "other");
        facts.repo_root = Some("/w/kb");
        assert_eq!(named(&rule, facts), owned("kb", "The kb", "registry"));
        facts.repo_root = Some("/elsewhere");
        facts.cwd = Some("/w/kb");
        assert_eq!(named(&rule, facts), owned("other", "other", "derived"));
        let covered = with_slug("-w-copies-one", "/w/copies/one", "x");
        assert_eq!(named(&rule, covered), owned("kb", "The kb", "registry"));

        let copy = with_slug("-t-tell", "/t/tell", "notes");
        assert_eq!(named(&rule, copy), owned("notes", "notes", "derived"));
        // A copy outside the roots of a repository declared by its own name.
        let copy = with_slug("-t-tell", "/t/tell", "kb");
        assert_eq!(named(&rule, copy), owned("kb", "The kb", "registry"));

        let plain = at("-t-tell", "/t/tell/");
        assert_eq!(named(&rule, plain), owned("-t-tell", "tell", "derived"));
        let bare = ProjectFacts {
            cwd: Some("/t/tell"),
            ..Default::default()
        };
        assert_eq!(named(&rule, bare), owned("/t/tell", "tell", "derived"));
        let key_only = ProjectFacts {
            key: Some("plain"),
            ..Default::default()
        };
        assert_eq!(named(&rule, key_only), owned("plain", "plain", "derived"));
        assert_eq!(rule.project_of(ProjectFacts::default()), None);
        assert_eq!(rule.project_of(at("", "")), None);
    }

    #[test]
    fn a_slug_that_names_nothing_is_none() {
        let rule = ProjectRule::default();
        for odd in ["", "-", "..", "_.-"] {
            let facts = with_slug("-t-tell", "/t/tell", odd);
            assert_eq!(
                named(&rule, facts),
                owned("-t-tell", "tell", "derived"),
                "{odd:?}"
            );
        }
        let odd_seen = vec![seen("-t-tell", "/t/tell", Some("--"), 9)];
        let rule = ProjectRule::new(vec![], vec![corpus(odd_seen)]);
        assert_eq!(rule.slug_of(at("-t-tell", "/t/tell")), None);
        assert_eq!(rule.slug_of_cwd("/t/tell"), None);
    }

    #[test]
    fn a_capture_without_a_slug_takes_the_newest_of_its_key_then_of_its_directory() {
        let one = corpus(vec![
            seen("-t-tell", "/t/tell", Some("early"), 10),
            seen("-t-tell", "/t/tell/web", Some("kb"), 20),
            seen("-t-moved", "/t/shared", Some("notes"), 5),
        ]);
        let two = corpus(vec![
            seen("-t-tell", "/t/tell", Some("late"), 15),
            seen("-t-moved", "/t/shared/", Some("newer"), 7),
        ]);
        let rule = ProjectRule::new(vec![], vec![one, two]);
        let of = |key, cwd| rule.slug_of(at(key, cwd));
        assert_eq!(of("-t-tell", "/t/tell"), Some("kb"));
        assert_eq!(of("-t-other", "/t/shared"), Some("newer"));
        assert_eq!(of("-t-other", "/t/other"), None);
        // Its own is never given up.
        let own = with_slug("-t-tell", "/t/tell", "mine");
        assert_eq!(rule.slug_of(own), Some("mine"));
        // A session that runs knows only where.
        assert_eq!(rule.slug_of_cwd("/t/tell/"), Some("kb"));
        assert_eq!(rule.slug_of_cwd("/t/shared"), Some("newer"));
        assert_eq!(rule.slug_of_cwd("/t"), None);
    }

    #[test]
    fn a_working_copy_keeps_its_name_beside_the_project() {
        let kb = def("base", "Knowledge base", &["/w/kb"]);
        let rule = ProjectRule::new(vec![kb], vec![]);
        let other = |facts| rule.other_folder(facts);
        assert_eq!(other(with_slug("k", "/t/tell", "kb")), Some("tell"));
        assert_eq!(other(with_slug("k", "/p/My_App", "my-app")), None);
        assert_eq!(other(at("-t-tell", "/t/tell")), None, "it IS the project");
        // Declared under another name: the folder of the repository is no copy.
        assert_eq!(other(with_slug("k", "/w/kb", "kb")), None);
        assert_eq!(other(with_slug("k", "/w/kb/.copies/a", "kb")), Some("a"));
        let mut rooted = with_slug("k", "/t/tell/web", "kb");
        rooted.repo_root = Some("/t/tell");
        assert_eq!(other(rooted), Some("tell"));
    }

    #[test]
    fn a_filter_keeps_its_project_and_a_derived_key_keeps_its_old_meaning() {
        let slugs = corpus(vec![
            seen("-t-old", "/t/old", Some("kb"), 1),
            seen("-t-old", "/t/old", None, 2),
        ]);
        let declared = vec![
            def("a", "A", &["/w/a/inner"]),
            def("b", "B", &["/w/a", "/w/b"]),
        ];
        let rule = ProjectRule::new(declared, vec![slugs]);
        let kb = rule.filter(" kb ");
        assert!(kb.matches(with_slug("-w-kb", "/w/kb", "kb")));
        assert!(kb.matches(with_slug("-t-tell", "/t/tell", "kb")));
        assert!(kb.matches(at("-t-old", "/t/old")));
        assert!(!kb.matches(with_slug("-w-b", "/w/b", "kb")), "declared");
        assert!(!kb.matches(at("-t-new", "/t/new")));

        let old_link = rule.filter("-t-tell");
        assert!(old_link.matches(with_slug("-t-tell", "/t/tell", "kb")));
        assert!(!old_link.matches(with_slug("-w-kb", "/w/kb", "kb")));

        let b = rule.filter("b");
        assert!(b.matches(at("-w-a-x", "/w/a/x")));
        assert!(!b.matches(at("-w-a-inner", "/w/a/inner")), "a comes first");
        assert!(b.matches(with_slug("-t-b2", "/t/b2", "b")));

        for all in [rule.filter("  "), ProjectFilter::default()] {
            assert!(all.matches(at("k", "/x")) && all.matches(ProjectFacts::default()));
        }
        assert!(!rule.filter("kb").matches(ProjectFacts::default()));
    }

    /// The only test that touches the process-global registry.
    #[test]
    fn the_next_rule_reads_what_was_installed() {
        set_project_registry(vec![def("kb", "kb", &["/installed/kb/*"])]);
        let rule = ProjectRule::installed(vec![]);
        set_project_registry(Vec::new());
        let facts = at("-installed-kb-x", "/installed/kb/x");
        assert_eq!(named(&rule, facts), owned("kb", "kb", "registry"));
        assert_eq!(rule.declared("kb").map(|d| d.roots.len()), Some(1));
        let later = ProjectRule::installed(vec![]);
        assert_eq!(named(&later, facts).0, "-installed-kb-x");
    }
}
