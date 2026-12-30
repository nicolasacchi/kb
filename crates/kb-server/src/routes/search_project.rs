//! `project=` of `GET /api/search`: which corpora, and which memories in them,
//! are of the project that was asked for.
//!
//! A project is asked for by what a list shows: its id or its label
//! ([`ProjectRule::asked`]), the one rule of the conversations. A corpus of
//! documents is of a project when kb KNOWS it: it is declared
//! (`[projects.X] kb`), it is called like the project, the project is one of its
//! `project_slugs`, or its folder lies in that repository. A memory is of the
//! project whose own corpus it lies in, or of those it is linked to. One for
//! every project is of none in particular, as when memories are read by project.
//!
//! What cannot be told is left out, never let through: a filter that was not
//! applied must not look as if it were.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use kb_core::config::CorpusKind;
use kb_core::session_bundle::project_key_of;
use kb_core::sessions::{ProjectFacts, ProjectFilter, ProjectIdentity, ProjectRule};
use kb_core::types::KbName;
use serde::Serialize;

use crate::routes::context::{
    classify_query_error, degraded_of, within_deadline, DegradedLane, QueryErrorClass,
};
use crate::routes::memory::project_name;
use crate::routes::search::{MemoryRows, Replacements};
use crate::routes::sessions::project_rule;
use crate::routes::{buffered_join, CorpusFut};
use crate::state::{KbContext, KbHandles};

/// A project that has the name that was asked for.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FoundProject {
    /// Asks for this one alone.
    pub project: String,
    pub label: String,
}

impl From<ProjectIdentity> for FoundProject {
    fn from(p: ProjectIdentity) -> Self {
        Self {
            project: p.id,
            label: p.label,
        }
    }
}

/// Every project that is called `param`.
pub(super) fn projects_named(rule: &ProjectRule, param: &str) -> Vec<FoundProject> {
    rule.named(param).into_iter().map(Into::into).collect()
}

/// Whose documents and memories a request keeps.
pub(super) struct OfProject {
    pub named: Vec<FoundProject>,
    /// Corpora that are of the project as a whole.
    whole: HashSet<String>,
    /// The memories of the project in other corpora, by corpus.
    some: HashMap<String, HashSet<String>>,
    /// Corpora whose links could not be read: they are left out, and named.
    pub degraded: Vec<DegradedLane>,
}

impl OfProject {
    /// Reads the links of the memories only for a request that asks memories.
    /// `memories` are the rows of every memory corpus then, empty otherwise.
    pub(super) async fn of(
        state: &KbHandles,
        param: &str,
        memories: &[MemoryRows<'_>],
        deadline: Option<Instant>,
    ) -> Self {
        let rule = project_rule(state).await;
        let asked = Asked::new(&rule, param);
        let whole: HashSet<String> = state
            .kbs
            .iter()
            .filter(|(name, ctx)| asked.owns(name, ctx))
            .map(|(name, _)| name.to_string())
            .collect();
        let mut of = Self {
            named: asked.projects.iter().cloned().map(Into::into).collect(),
            whole,
            some: HashMap::new(),
            degraded: Vec::new(),
        };
        of.read_links(state, &asked, memories, deadline).await;
        of.add_replaced(memories);
        of
    }

    async fn read_links(
        &mut self,
        state: &KbHandles,
        asked: &Asked<'_>,
        memories: &[MemoryRows<'_>],
        deadline: Option<Instant>,
    ) {
        type Links = HashMap<String, HashSet<String>>;
        let mut reads: Vec<CorpusFut<'_, (&str, Result<Links, QueryErrorClass>)>> = Vec::new();
        for (name, ctx) in &state.kbs {
            let kb = name.as_str();
            let shared = ctx.memory_scope.as_deref() == Some("global");
            if !shared || !memories.iter().any(|m| m.kb == kb) {
                continue;
            }
            reads.push(Box::pin(async move {
                let links = match within_deadline(deadline, ctx.storage.memory_links_all()).await {
                    Ok(Ok(links)) => Ok(links),
                    Ok(Err(e)) => {
                        tracing::warn!(kb, error = %e, "search: links of the memories unreadable; corpus is left out");
                        Err(classify_query_error(&e.to_string()))
                    }
                    Err(()) => Err(QueryErrorClass::Timeout),
                };
                (kb, links)
            }));
        }
        for (kb, links) in buffered_join(reads, state.fanout_cap).await {
            let links = match links {
                Ok(links) => links,
                Err(class) => {
                    self.degraded.push(degraded_of(kb, "search", class));
                    continue;
                }
            };
            let ours = links.into_iter().filter(|(_, to)| {
                to.iter()
                    .any(|to| asked.is_called(project_name(to)) || self.whole.contains(to))
            });
            let ours: HashSet<String> = ours.map(|(id, _)| id).collect();
            if !ours.is_empty() {
                self.some.insert(kb.to_string(), ours);
            }
        }
    }

    /// A replaced memory is of the project when the one in its place is: it is
    /// found, and leads there.
    fn add_replaced(&mut self, memories: &[MemoryRows<'_>]) {
        let replacements = Replacements::of(memories);
        let mut more: Vec<(&str, &str)> = Vec::new();
        for corpus in memories {
            let Ok(rows) = &corpus.rows else { continue };
            for row in rows.iter() {
                let id = row.doc.id.as_str();
                if self.keeps(corpus.kb, id) {
                    continue;
                }
                let newest = replacements.newest(corpus.kb, id);
                if newest.is_some_and(|(by, d)| self.keeps(by, &d.id)) {
                    more.push((corpus.kb, id));
                }
            }
        }
        for (kb, id) in more {
            let known = self.some.entry(kb.to_string()).or_default();
            known.insert(id.to_string());
        }
    }

    /// Something in this corpus can be of the project.
    pub(super) fn has(&self, kb: &str) -> bool {
        self.whole.contains(kb) || self.some.contains_key(kb)
    }

    /// Every row of this corpus is of the project.
    pub(super) fn has_all(&self, kb: &str) -> bool {
        self.whole.contains(kb)
    }

    pub(super) fn keeps(&self, kb: &str, id: &str) -> bool {
        self.whole.contains(kb) || self.some.get(kb).is_some_and(|ids| ids.contains(id))
    }
}

/// The question, with every name the projects have.
struct Asked<'a> {
    rule: &'a ProjectRule,
    filter: ProjectFilter,
    projects: Vec<ProjectIdentity>,
    names: HashSet<String>,
}

impl<'a> Asked<'a> {
    fn new(rule: &'a ProjectRule, param: &str) -> Self {
        let projects = rule.named(param);
        let mut names = HashSet::from([param.trim().to_string()]);
        for p in &projects {
            names.insert(p.id.clone());
            // A corpus that carries the label is of the other project when that
            // is the id of one: this one was asked for alone.
            let others = rule.named(&p.label);
            if !others.iter().any(|o| o.id == p.label && o.id != p.id) {
                names.insert(p.label.clone());
            }
        }
        Self {
            rule,
            filter: rule.asked(param),
            projects,
            names,
        }
    }

    fn is_called(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// Whether all of a corpus is of the project.
    fn owns(&self, name: &KbName, ctx: &KbContext) -> bool {
        match ctx.kind {
            // Conversations have a search of their own, with this filter.
            CorpusKind::Sessions => return false,
            // One that every project reads.
            CorpusKind::Memory if ctx.memory_scope.as_deref() != Some("project") => return false,
            CorpusKind::Memory | CorpusKind::Documents | CorpusKind::Files => {}
        }
        let declared = self.projects.iter().any(|p| {
            let def = self.rule.declared(&p.id);
            def.and_then(|d| d.kb.as_deref()) == Some(name.as_str())
        });
        declared
            || self.is_called(project_name(name.as_str()))
            || ctx.project_slugs.iter().any(|slug| self.is_called(slug))
            || (ctx.kind == CorpusKind::Documents && self.is_there(ctx))
    }

    /// Whether a session at work in the folder of this corpus would be one of
    /// the project.
    fn is_there(&self, ctx: &KbContext) -> bool {
        let folder = ctx.source_path.to_string_lossy();
        let root = ctx.git_root.as_ref().map(|root| root.to_string_lossy());
        let key = project_key_of(root.as_deref().unwrap_or(&folder));
        self.filter.matches(ProjectFacts {
            key: Some(&key),
            repo_root: root.as_deref(),
            cwd: Some(&folder),
            slug: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::{CorpusProjects, ProjectRow};
    use std::sync::Arc;

    /// Two projects are shown as `other`, and a corpus `other` is of the one
    /// whose id that is: the first one, asked for alone, must not have it.
    #[test]
    fn a_project_asked_for_alone_has_no_corpus_of_its_namesake() {
        let row = |folder: &str, slug: Option<&str>| ProjectRow {
            key: Some(folder.replace('/', "-")),
            cwd: Some(folder.into()),
            slug: slug.map(str::to_string),
            ..Default::default()
        };
        let rows = vec![
            row("/a/other", None),
            row("/c/x", Some("other")),
            row("/a/shed", None),
        ];
        let rows = Arc::new(CorpusProjects::from_rows(rows));
        let rule = ProjectRule::new(Vec::new(), vec![rows]);

        let alone = Asked::new(&rule, "-a-other");
        assert_eq!(alone.projects.len(), 1);
        assert!(alone.is_called("-a-other") && !alone.is_called("other"));
        let both = Asked::new(&rule, "other");
        assert_eq!(both.projects.len(), 2);
        assert!(both.is_called("-a-other") && both.is_called("other"));
        // Nobody else has this name, so the folder is enough.
        assert!(Asked::new(&rule, "-a-shed").is_called("shed"));
    }
}
