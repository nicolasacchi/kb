//! Which corpora belong to a project: ONE rule, for the corpus menu, the way
//! from a session or a terminal to the documents, and the "save in" lists.
//!
//! 1. the corpora the operator names for the project: `kb`, then `corpora`
//!    (`[projects.<id>]`), in that order. This is how one outside the folder
//!    belongs to it;
//! 2. every corpus with a folder inside a folder of the project. A declared
//!    project has its `roots`; any other, and a declared one without roots, the
//!    main folder of its sessions ([`super::starts::main_folders`]).
//!
//! A folder that was only derived gives way to a nearer one: a session once
//! started in the home folder does not make every corpus below it part of a
//! project "home". A declared root says what it says and takes all it holds.
//!
//! Many to many: a corpus can belong to two projects, a project to none. The
//! answer is only ever OFFERED; nothing here chooses a corpus, and nothing here
//! is a rank, a filter of search or an access rule.
//!
//! Pure: folders are strings of the machine the agents run on, compared by path
//! component. A rule that knows repositories and their working copies adds
//! folders to [`ProjectPlace::folders`]; the rest stays.

use std::collections::BTreeSet;

use super::projects::{root_matches, same_folder_name, ProjectRule};
use super::starts::{MainFolder, StartRow};

/// A corpus and the folders of the host its files are in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CorpusPlace {
    pub kb: String,
    pub folders: Vec<String>,
}

/// A project and where it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectPlace {
    pub id: String,
    pub label: String,
    /// Absolute, without a slash at the end.
    pub folders: Vec<String>,
    /// The operator wrote the folders down.
    pub declared: bool,
    /// The corpora the operator names for it, the first one first.
    pub named: Vec<String>,
    /// The operator says that its repository is public.
    pub public: bool,
}

impl ProjectPlace {
    /// How near the project's folder is to `path`: the length of the longest
    /// one that holds it.
    fn reach(&self, path: &str) -> Option<usize> {
        let holding = self.folders.iter().filter(|f| root_matches(f, path));
        holding.map(String::len).max()
    }

    fn holds(&self, corpus: &CorpusPlace) -> bool {
        corpus.folders.iter().any(|f| self.reach(f).is_some())
    }
}

/// Why a corpus belongs to a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// The configuration names it.
    Named,
    /// It lies in a folder of the project.
    Folder,
}

impl Link {
    pub fn as_str(self) -> &'static str {
        match self {
            Link::Named => "named",
            Link::Folder => "folder",
        }
    }
}

/// The projects kb knows, the declared ones first.
pub fn places(rule: &ProjectRule, main: &[MainFolder]) -> Vec<ProjectPlace> {
    let derived = |id: &str| main.iter().find(|m| m.id == id);
    let mut out: Vec<ProjectPlace> = rule
        .all_declared()
        .iter()
        .map(|d| {
            let roots: Vec<String> = d.roots.iter().filter(|r| !r.is_empty()).cloned().collect();
            let declared = !roots.is_empty();
            let folders = if declared {
                roots
            } else {
                derived(&d.id)
                    .map(|m| m.folder.clone())
                    .into_iter()
                    .collect()
            };
            ProjectPlace {
                id: d.id.clone(),
                label: d.label.clone(),
                folders,
                declared,
                named: d.kb.iter().chain(&d.corpora).cloned().collect(),
                public: d.public,
            }
        })
        .collect();
    for m in main {
        if out.iter().all(|p| p.id != m.id) {
            out.push(ProjectPlace {
                id: m.id.clone(),
                label: m.label.clone(),
                folders: vec![m.folder.clone()],
                ..ProjectPlace::default()
            });
        }
    }
    // `/` holds everything and is nobody's project.
    for p in &mut out {
        p.folders.retain(|f| !f.trim_end_matches('/').is_empty());
    }
    out
}

/// The project a page means by `asked`: its id, the slug or key its sessions
/// carry, its label, or the name of one of its folders, in that order. A page
/// knows only what its session or terminal says, which is the name of the
/// repository and not of the entry in the configuration.
pub fn project_named<'a>(
    asked: &str,
    places: &'a [ProjectPlace],
    rule: &ProjectRule,
    rows: &[&StartRow],
) -> Option<&'a ProjectPlace> {
    let asked = asked.trim();
    if asked.is_empty() {
        return None;
    }
    let by_id = |id: &str| places.iter().find(|p| p.id == id);
    if let Some(declared) = rule.declared(asked) {
        return by_id(&declared.id);
    }
    let its: Vec<&StartRow> = rows
        .iter()
        .copied()
        .filter(|r| {
            r.project_slug.as_deref() == Some(asked) || r.project_key.as_deref() == Some(asked)
        })
        .collect();
    let ids: BTreeSet<String> = its
        .iter()
        .filter_map(|r| rule.project_of(r.facts()))
        .map(|p| p.id)
        .collect();
    // One of its working copies can lie outside the declared folders.
    let known: Vec<&ProjectPlace> = ids.iter().filter_map(|id| by_id(id)).collect();
    known
        .iter()
        .find(|p| rule.declared(&p.id).is_some())
        .copied()
        .or_else(|| by_id(asked))
        .or_else(|| known.first().copied())
        // Two names of one folder are one project there, under one of them.
        .or_else(|| {
            let worked_in = |p: &&ProjectPlace| {
                let is = |r: &&StartRow| p.folders.iter().any(|f| f == r.root());
                its.iter().any(is)
            };
            places.iter().find(worked_in)
        })
        .or_else(|| places.iter().find(|p| p.label == asked))
        .or_else(|| {
            let called = |p: &&ProjectPlace| p.folders.iter().any(|f| same_folder_name(f, asked));
            places.iter().find(called)
        })
}

/// The corpora of `project`, the named ones first, then those in its folders by
/// name. Each once. A name that is no corpus is left out.
pub fn corpora_of(
    project: &ProjectPlace,
    places: &[ProjectPlace],
    corpora: &[CorpusPlace],
) -> Vec<(String, Link)> {
    let mut out: Vec<(String, Link)> = Vec::new();
    for name in &project.named {
        let known = corpora.iter().any(|c| &c.kb == name);
        if known && out.iter().all(|(kb, _)| kb != name) {
            out.push((name.clone(), Link::Named));
        }
    }
    let nearest = |folder: &str| {
        let Some(own) = project.reach(folder) else {
            return false;
        };
        let nearer = |p: &ProjectPlace| p.id != project.id && p.reach(folder) > Some(own);
        project.declared || !places.iter().any(nearer)
    };
    let mut inside: Vec<&str> = corpora
        .iter()
        .filter(|c| c.folders.iter().any(|f| nearest(f)))
        .map(|c| c.kb.as_str())
        .collect();
    inside.sort_unstable();
    for kb in inside {
        if out.iter().all(|(held, _)| held != kb) {
            out.push((kb.to_string(), Link::Folder));
        }
    }
    out
}

/// The corpora whose files are part of a repository that is public. kb asks no
/// network and guesses nothing from a remote: it knows only what the operator
/// wrote down (`public = true`), and only for what lies INSIDE the folder. A
/// corpus that is named from outside is not in that repository.
pub fn in_public_repositories(
    places: &[ProjectPlace],
    corpora: &[CorpusPlace],
) -> BTreeSet<String> {
    let public = |c: &&CorpusPlace| places.iter().any(|p| p.public && p.holds(c));
    corpora
        .iter()
        .filter(public)
        .map(|c| c.kb.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::projects::ProjectDef;
    use super::super::starts::main_folders;
    use super::*;

    fn def(id: &str, roots: &[&str]) -> ProjectDef {
        ProjectDef {
            id: id.into(),
            label: format!("The {id}"),
            roots: roots.iter().map(|r| r.to_string()).collect(),
            ..ProjectDef::default()
        }
    }

    fn corpus(kb: &str, folders: &[&str]) -> CorpusPlace {
        CorpusPlace {
            kb: kb.into(),
            folders: folders.iter().map(|f| f.to_string()).collect(),
        }
    }

    /// A session of `slug` in `folder`, by either agent.
    fn session(id: &str, harness: &str, slug: &str, folder: &str) -> StartRow {
        StartRow {
            session_id: id.into(),
            started_at: 100,
            ended_at: 200,
            harness: harness.into(),
            cwd: folder.into(),
            project_key: Some(folder.replace('/', "-")),
            project_slug: Some(slug.into()),
            ..StartRow::default()
        }
    }

    struct World {
        rule: ProjectRule,
        rows: Vec<StartRow>,
        places: Vec<ProjectPlace>,
        corpora: Vec<CorpusPlace>,
    }

    fn world(defs: Vec<ProjectDef>, rows: Vec<StartRow>, corpora: Vec<CorpusPlace>) -> World {
        let rule = ProjectRule::new(defs, vec![]);
        let places = places(&rule, &main_folders(rows.iter(), &rule));
        World {
            rule,
            rows,
            places,
            corpora,
        }
    }

    impl World {
        fn project(&self, asked: &str) -> Option<&ProjectPlace> {
            let rows: Vec<&StartRow> = self.rows.iter().collect();
            project_named(asked, &self.places, &self.rule, &rows)
        }

        /// `name:why` of each corpus of the project a page calls `asked`.
        fn of(&self, asked: &str) -> Vec<String> {
            let Some(p) = self.project(asked) else {
                return vec!["no project".into()];
            };
            corpora_of(p, &self.places, &self.corpora)
                .into_iter()
                .map(|(kb, why)| format!("{kb}:{}", why.as_str()))
                .collect()
        }
    }

    #[test]
    fn a_corpus_inside_a_folder_of_the_project_belongs_to_it() {
        let w = world(
            vec![def("garden", &["/w/garden/*", "/copies/garden-fix"])],
            vec![],
            vec![
                corpus("plans", &["/w/garden/docs/plans"]),
                corpus("copy", &["/copies/garden-fix/docs"]),
                corpus("whole", &["/w/garden"]),
                corpus("beside", &["/w/garden-old/docs"]),
                corpus("above", &["/w"]),
                corpus("nowhere", &[]),
            ],
        );
        assert_eq!(
            w.of("garden"),
            ["copy:folder", "plans:folder", "whole:folder"]
        );
    }

    #[test]
    fn named_ones_come_first_and_can_lie_anywhere() {
        let mut garden = def("garden", &["/w/garden"]);
        garden.kb = Some("plans".into());
        garden.corpora = vec!["research".into(), "gone".into(), "plans".into()];
        let w = world(
            vec![garden],
            vec![],
            vec![
                corpus("atlas", &["/w/garden/atlas"]),
                corpus("plans", &["/w/garden/plans"]),
                corpus("research", &["/private/research"]),
            ],
        );
        assert_eq!(
            w.of("garden"),
            ["plans:named", "research:named", "atlas:folder"]
        );
    }

    #[test]
    fn an_undeclared_project_has_the_main_folder_of_its_sessions_whoever_ran_them() {
        for harness in ["claude", "omp"] {
            let w = world(
                vec![],
                vec![
                    session("s1", harness, "garden", "/w/garden"),
                    // A working copy is not where the project's documents are.
                    session("s2", harness, "garden", "/copies/garden-fix"),
                ],
                vec![
                    corpus("plans", &["/w/garden/plans"]),
                    corpus("kitchen", &["/w/kitchen"]),
                ],
            );
            assert_eq!(w.of("garden"), ["plans:folder"], "{harness}");
            assert_eq!(w.of("kitchen"), ["no project"], "{harness}");
        }
    }

    #[test]
    fn a_derived_folder_gives_way_to_a_nearer_one_and_a_declared_one_does_not() {
        let rows = || {
            vec![
                session("s1", "claude", "me", "/home/me"),
                session("s2", "omp", "garden", "/home/me/garden"),
            ]
        };
        let corpora = || {
            vec![
                corpus("plans", &["/home/me/garden/plans"]),
                corpus("diary", &["/home/me/diary"]),
            ]
        };
        let w = world(vec![], rows(), corpora());
        assert_eq!(w.of("me"), ["diary:folder"]);
        assert_eq!(w.of("garden"), ["plans:folder"]);
        // Written down, it holds both; and a corpus can be in two projects.
        let w = world(vec![def("all", &["/home/me"])], rows(), corpora());
        assert_eq!(w.of("all"), ["diary:folder", "plans:folder"]);
        let two = vec![
            def("all", &["/home/me"]),
            def("garden", &["/home/me/garden"]),
        ];
        let w = world(two, vec![], corpora());
        assert_eq!(w.of("all"), ["diary:folder", "plans:folder"]);
        assert_eq!(w.of("garden"), ["plans:folder"]);
    }

    #[test]
    fn a_declared_project_without_folders_takes_the_derived_one() {
        let mut garden = def("garden", &[]);
        garden.corpora = vec!["research".into()];
        let w = world(
            vec![garden, def("empty", &[])],
            vec![session("s1", "omp", "garden", "/w/garden")],
            vec![
                corpus("plans", &["/w/garden/plans"]),
                corpus("research", &["/r"]),
            ],
        );
        assert_eq!(w.of("garden"), ["research:named", "plans:folder"]);
        assert_eq!(w.of("empty"), Vec::<String>::new());
    }

    #[test]
    fn the_root_folder_is_nobodys_project() {
        let w = world(
            vec![def("all", &["/"])],
            vec![session("s1", "claude", "root", "/")],
            vec![corpus("plans", &["/w/plans"])],
        );
        assert!(w.of("all").is_empty());
        assert!(w.of("root").iter().all(|k| k == "no project"));
    }

    #[test]
    fn a_page_may_call_the_project_by_the_name_of_its_repository() {
        let w = world(
            vec![def("site", &["/w/garden"]), def("shed", &["/w/tool-shed"])],
            vec![
                // Newest first is not relied on: this copy is outside the roots.
                session("s0", "omp", "garden", "/copies/fix"),
                session("s1", "claude", "garden", "/w/garden"),
            ],
            vec![
                corpus("plans", &["/w/garden/plans"]),
                corpus("tools", &["/w/tool-shed/doc"]),
            ],
        );
        for name in ["site", "garden", " garden ", "The site"] {
            assert_eq!(w.of(name), ["plans:folder"], "{name}");
        }
        assert_eq!(w.of("tool-shed"), ["tools:folder"]);
        for name in ["", "  ", "greenhouse"] {
            assert_eq!(w.of(name), ["no project"], "{name:?}");
        }
    }

    #[test]
    fn a_project_whose_folder_has_two_names_answers_to_both() {
        let w = world(
            vec![],
            vec![
                session("s1", "claude", "garden", "/w/garden"),
                session("s2", "omp", "garden-app", "/w/garden"),
            ],
            vec![corpus("plans", &["/w/garden/plans"])],
        );
        for name in ["garden", "garden-app"] {
            assert_eq!(w.of(name), ["plans:folder"], "{name}");
        }
    }

    #[test]
    fn host_paths_say_where_a_corpus_lies_on_the_host() {
        let mount = |lines: &[(&str, &str)]| {
            let pairs = lines.iter().map(|(h, s)| (h.to_string(), s.to_string()));
            let root = std::path::PathBuf::from("/no-such/notes");
            crate::sessions::CorpusMount {
                kb: "notes".into(),
                host_roots: crate::sessions::host_roots_for(&root, &pairs.collect()),
                source_root: root,
            }
            .host_folders()
        };
        let folders = |paths: &[&str]| -> Vec<std::path::PathBuf> {
            paths.iter().map(std::path::PathBuf::from).collect()
        };
        // Without the table the daemon sees what the agents see.
        assert_eq!(mount(&[]), folders(&["/no-such/notes"]));
        assert_eq!(
            mount(&[("/w/garden/notes", "/no-such/notes")]),
            folders(&["/w/garden/notes"])
        );
        assert_eq!(
            mount(&[("/w/garden", "/no-such")]),
            folders(&["/w/garden/notes"])
        );
        // The nearer line is the one that is mounted; one below adds its folder.
        assert_eq!(
            mount(&[
                ("/w", "/no-such"),
                ("/w/garden/notes", "/no-such/notes"),
                ("/w/shed/daily", "/no-such/notes/daily"),
            ]),
            folders(&["/w/garden/notes", "/w/shed/daily"])
        );
    }

    #[test]
    fn only_what_lies_in_a_repository_said_to_be_public_is_public() {
        let mut garden = def("garden", &["/w/garden"]);
        garden.public = true;
        garden.corpora = vec!["research".into()];
        let w = world(
            vec![garden, def("kitchen", &["/w/kitchen"])],
            vec![],
            vec![
                corpus("plans", &["/w/garden/plans"]),
                corpus("research", &["/private/research"]),
                corpus("menus", &["/w/kitchen/menus"]),
            ],
        );
        let public = in_public_repositories(&w.places, &w.corpora);
        assert_eq!(public.into_iter().collect::<Vec<_>>(), ["plans"]);
    }
}
