//! Which files of each repo changed since the daemon started.
//!
//! The copies of the index kept in memory ([`crate::search::FileIndex`],
//! [`crate::search::SymbolIndex`]) ask here whether they are still good.
//! [`Store::generation`] cannot say: it is one number for all repos, so one
//! saved file made every copy of every repo be read again, and for the symbols
//! of a large repo that is tens of seconds of disk.
//!
//! Only what those copies show counts as a change: a row of `files`, or the
//! symbols of a blob some row points at.

use super::*;
use std::collections::{BTreeSet, VecDeque};

/// The changes of a repo kept by path. A copy that is further behind is read
/// again as a whole, which for so many files is not slower.
const CHANGES_KEPT: usize = 1024;

/// The changes of one repo.
#[derive(Default)]
pub(super) struct RepoChanges {
    /// How many there were.
    generation: u64,
    /// The path of each of the last ones, the newest at the end.
    paths: VecDeque<String>,
}

impl Store {
    /// How many changes `repo_id` had: a copy made at this number is good
    /// until it moves.
    pub fn repo_generation(&self, repo_id: i64) -> u64 {
        self.changes
            .lock()
            .get(&repo_id)
            .map_or(0, |c| c.generation)
    }

    /// What a copy made at `generation` lacks: the files changed since, and
    /// the number it is good for once they are read again. `None` when there
    /// were too many to know them.
    pub fn changed_since(&self, repo_id: i64, generation: u64) -> Option<(u64, BTreeSet<String>)> {
        let all = self.changes.lock();
        let changes = all.get(&repo_id)?;
        let behind = usize::try_from(changes.generation.checked_sub(generation)?).ok()?;
        let first = changes.paths.len().checked_sub(behind)?;
        let paths = changes.paths.range(first..).cloned().collect();
        Some((changes.generation, paths))
    }

    /// To be called after the change is committed: a copy made in between is
    /// then read once too often instead of never again.
    pub(super) fn note_changes<'a>(&self, changed: impl IntoIterator<Item = (i64, &'a str)>) {
        let mut all = self.changes.lock();
        for (repo_id, path) in changed {
            let changes = all.entry(repo_id).or_default();
            changes.generation += 1;
            if changes.paths.len() == CHANGES_KEPT {
                changes.paths.pop_front();
            }
            changes.paths.push_back(path.to_string());
        }
    }
}
