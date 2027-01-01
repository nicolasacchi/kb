//! A pair of double memories as ONE decision: which copy to give up, which
//! projects would lose the memory by it, and the links the copy that stays
//! needs first so that as few as possible do.
//!
//! Read by the triage queue only, for display and for the person's answer.
//! Nothing here reaches recall's scoring (invariant #10).

use super::verdicts::asking_name;
use crate::routes::memory_links::LinksResponse;
use serde::Serialize;
use std::collections::{BTreeSet, HashSet};

/// The link that means "every project" (`memory_links`).
const EVERY: &str = "*";

/// The projects whose agents get a memory.
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "MemoryReach")
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Reach {
    pub every_project: bool,
    /// Sorted names; empty when `every_project`. Both empty = nobody.
    pub projects: Vec<String>,
}

impl Reach {
    fn every() -> Self {
        Self {
            every_project: true,
            projects: Vec::new(),
        }
    }

    fn of(projects: BTreeSet<String>) -> Self {
        Self {
            every_project: false,
            projects: projects.into_iter().collect(),
        }
    }

    /// Do the agents of `project` get it? However the name is written.
    pub(super) fn reaches(&self, project: &str) -> bool {
        let asked = asking_name(project);
        self.every_project || self.projects.iter().any(|p| asking_name(p) == asked)
    }

    pub(super) fn is_nobody(&self) -> bool {
        !self.every_project && self.projects.is_empty()
    }

    fn and(&self, other: &Self) -> Self {
        if self.every_project || other.every_project {
            return Self::every();
        }
        Self::of(
            self.projects
                .iter()
                .chain(&other.projects)
                .cloned()
                .collect(),
        )
    }

    /// What `self` has and `other` has not. "Every project" minus a few names
    /// is still said as "every project": the rest has no names here.
    fn without(&self, other: &Self) -> Self {
        if other.every_project {
            return Self::default();
        }
        if self.every_project {
            return self.clone();
        }
        Self::of(
            self.projects
                .iter()
                .filter(|p| !other.projects.contains(p))
                .cloned()
                .collect(),
        )
    }
}

/// `memory-alpha` holds the memories of the project `alpha`, and a link to
/// either name means that project.
pub(in crate::routes) fn project_name(kb: &str) -> &str {
    kb.strip_prefix("memory-")
        .filter(|rest| !rest.is_empty())
        .unwrap_or(kb)
}

/// Who gets a memory of a corpus: everybody for a global one, only `project`
/// for a project's own. Links narrow that; none, or `*`, narrows nothing (the
/// rule of `visible_to`).
pub(super) fn reach_of(project: Option<&str>, links: Option<&HashSet<String>>) -> Reach {
    let named: BTreeSet<String> = links
        .filter(|set| !set.contains(EVERY))
        .into_iter()
        .flatten()
        .map(|kb| project_name(kb).to_string())
        .collect();
    match project {
        None if named.is_empty() => Reach::every(),
        None => Reach::of(named),
        Some(p) if named.is_empty() || named.contains(p) => {
            Reach::of(BTreeSet::from([p.to_string()]))
        }
        Some(_) => Reach::default(),
    }
}

/// The links `kept` needs so that every project linked to `gone` gets it too.
/// `None` when it has them. Never narrows: a copy without links is given to
/// everybody, and one link would take it from all the others. `known` are the
/// corpora of this daemon; the links route refuses any other name.
fn links_to_carry(
    kept: Option<&HashSet<String>>,
    gone: Option<&HashSet<String>>,
    known: &HashSet<String>,
) -> Option<LinksResponse> {
    let open =
        |set: Option<&HashSet<String>>| set.is_none_or(|s| s.is_empty() || s.contains(EVERY));
    if open(kept) {
        return None;
    }
    let mut names: BTreeSet<&String> = kept.into_iter().flatten().collect();
    let before = names.len();
    names.extend(
        gone.into_iter()
            .flatten()
            .filter(|kb| *kb != EVERY && known.contains(*kb)),
    );
    let global = open(gone);
    if !global && names.len() == before {
        return None;
    }
    Some(LinksResponse {
        global,
        linked_kbs: names
            .into_iter()
            .filter(|kb| known.contains(*kb))
            .cloned()
            .collect(),
    })
}

/// One copy, as the choice between two reads it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Side<'a> {
    pub kb: &'a str,
    pub id: &'a str,
    pub written: Option<i64>,
    pub pinned: bool,
    /// The project whose own corpus this copy lies in; `None` = a global one.
    pub project: Option<&'a str>,
    pub links: Option<&'a HashSet<String>>,
    /// Its salience is under the floor of its corpus: no agent gets it.
    pub faint: bool,
}

impl Side<'_> {
    pub(super) fn reach(&self) -> Reach {
        if self.faint && !self.pinned {
            return Reach::default();
        }
        reach_of(self.project, self.links)
    }

    fn age_key(&self) -> (i64, &str, &str) {
        (self.written.unwrap_or(0), self.kb, self.id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Plan {
    /// The FIRST of the two sides is the one to give up.
    pub first_goes: bool,
    /// Links to write on the copy that stays, before the other is forgotten.
    pub carry: Option<LinksResponse>,
    /// Who would no longer get the memory, `carry` counted in.
    pub lost: Reach,
}

/// Gives up the older copy, unless a project would lose the memory by it and
/// none would the other way round. A pinned copy is never given up: somebody
/// said keep. `None` when both are pinned.
pub(super) fn plan(a: &Side<'_>, b: &Side<'_>, known: &HashSet<String>) -> Option<Plan> {
    let giving_up = |first_goes: bool| {
        let (gone, kept) = if first_goes { (a, b) } else { (b, a) };
        if gone.pinned {
            return None;
        }
        let carry = links_to_carry(kept.links, gone.links, known);
        let set: Option<HashSet<String>> = carry.as_ref().map(|c| {
            let every = c.global.then(|| EVERY.to_string());
            c.linked_kbs.iter().cloned().chain(every).collect()
        });
        let after = Side {
            links: set.as_ref().or(kept.links),
            ..*kept
        };
        Some(Plan {
            first_goes,
            // Of both: writing the links drops a name this daemon does not know.
            lost: gone.reach().and(&kept.reach()).without(&after.reach()),
            carry,
        })
    };
    let first_is_older = a.age_key() <= b.age_key();
    match (giving_up(first_is_older), giving_up(!first_is_older)) {
        (Some(older), Some(newer)) => {
            let flip = !older.lost.is_nobody() && newer.lost.is_nobody();
            Some(if flip { newer } else { older })
        }
        (older, newer) => older.or(newer),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn reach(names: &[&str]) -> Reach {
        Reach::of(names.iter().map(|n| n.to_string()).collect())
    }

    fn side<'a>(
        id: &'a str,
        written: i64,
        project: Option<&'a str>,
        links: Option<&'a HashSet<String>>,
    ) -> Side<'a> {
        Side {
            kb: "facts",
            id,
            written: Some(written),
            pinned: false,
            project,
            links,
            faint: false,
        }
    }

    #[test]
    fn who_gets_a_memory_follows_its_corpus_and_its_links() {
        assert_eq!(reach_of(None, None), Reach::every());
        assert_eq!(reach_of(None, Some(&set(&[]))), Reach::every());
        assert_eq!(reach_of(None, Some(&set(&["*", "alpha"]))), Reach::every());
        assert_eq!(
            reach_of(None, Some(&set(&["memory-beta", "alpha", "beta"]))),
            reach(&["alpha", "beta"])
        );
        assert_eq!(reach_of(Some("alpha"), None), reach(&["alpha"]));
        assert_eq!(
            reach_of(Some("alpha"), Some(&set(&["memory-alpha"]))),
            reach(&["alpha"])
        );
        assert_eq!(
            reach_of(Some("alpha"), Some(&set(&["beta"]))),
            Reach::default()
        );
    }

    #[test]
    fn the_older_copy_goes_and_its_projects_move_to_the_newer_one() {
        let known = set(&["alpha", "beta"]);
        let (old_links, new_links) = (set(&["alpha", "removed"]), set(&["beta"]));
        let old = side("old", 10, None, Some(&old_links));
        let new = side("new", 20, None, Some(&new_links));
        for (a, b, first_goes) in [(&old, &new, true), (&new, &old, false)] {
            let plan = plan(a, b, &known).unwrap();
            assert_eq!(plan.first_goes, first_goes);
            let carry = plan.carry.unwrap();
            assert!(!carry.global);
            // "removed" is no corpus of this daemon: the links route would
            // refuse it, and the card says that it is lost.
            assert_eq!(carry.linked_kbs, ["alpha", "beta"]);
            assert_eq!(plan.lost, reach(&["removed"]));
        }
    }

    #[test]
    fn a_copy_given_to_everybody_is_never_narrowed_by_links() {
        let known = set(&["alpha"]);
        let links = set(&["alpha"]);
        let old = side("old", 10, None, Some(&links));
        let new = side("new", 20, None, None);
        let plan = plan(&old, &new, &known).unwrap();
        assert!(plan.first_goes);
        assert_eq!(plan.carry, None);
        assert!(plan.lost.is_nobody());
    }

    #[test]
    fn a_narrow_newer_copy_is_opened_when_the_older_one_was_for_everybody() {
        let known = set(&["alpha"]);
        let links = set(&["alpha"]);
        let old = side("old", 10, None, None);
        let new = side("new", 20, None, Some(&links));
        let plan = plan(&old, &new, &known).unwrap();
        assert!(plan.first_goes);
        assert!(plan.carry.unwrap().global);
        assert!(plan.lost.is_nobody());
    }

    /// Links cannot carry a memory out of a project's own corpus: only that
    /// project reads it.
    #[test]
    fn two_corpora_keep_the_copy_that_reaches_more() {
        let known = set(&["alpha", "beta"]);
        let shared = side("a", 10, None, None);
        let own = side("b", 20, Some("alpha"), None);
        let plan_shared = plan(&shared, &own, &known).unwrap();
        assert!(!plan_shared.first_goes, "the newer copy goes here");
        assert!(plan_shared.lost.is_nobody());

        // Both ways lose a project: the older goes, and the card says who.
        let other = side("c", 30, Some("beta"), None);
        let plan_own = plan(&own, &other, &known).unwrap();
        assert!(plan_own.first_goes);
        assert_eq!(plan_own.lost, reach(&["alpha"]));
    }

    #[test]
    fn a_copy_no_agent_gets_does_not_replace_one_they_do() {
        let known = set(&[]);
        let old = side("old", 10, None, None);
        let faint = Side {
            faint: true,
            ..side("new", 20, None, None)
        };
        let plan = plan(&old, &faint, &known).unwrap();
        assert!(!plan.first_goes, "the faint copy goes");
        assert!(plan.lost.is_nobody());
    }

    #[test]
    fn a_pinned_copy_stays_and_two_pinned_ones_are_no_question() {
        let known = set(&[]);
        let new = side("new", 20, None, None);
        let old = Side {
            pinned: true,
            ..side("old", 10, None, None)
        };
        assert!(!plan(&old, &new, &known).unwrap().first_goes);
        let new = Side {
            pinned: true,
            ..new
        };
        assert_eq!(plan(&old, &new, &known), None);
    }

    #[test]
    fn equal_dates_choose_the_same_copy_whichever_comes_first() {
        let known = set(&[]);
        let (a, b) = (side("a", 10, None, None), side("b", 10, None, None));
        assert!(plan(&a, &b, &known).unwrap().first_goes);
        assert!(!plan(&b, &a, &known).unwrap().first_goes);
    }
}
