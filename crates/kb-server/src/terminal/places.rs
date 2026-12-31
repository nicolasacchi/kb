//! Where the folders of the terminals stand in git, as the runner last said.
//!
//! The runner asks git (`kb_term::runner::place`) and every row of its list
//! carries the answer. Each list that reaches the daemon leaves the answers here
//! ([`note`](Places::note)), so that whatever names a project by a folder, a
//! terminal, a session that runs, a push, names it by the MAIN folder of its
//! repository and by the same rule ([`Places::project_of`]). Nothing here asks
//! by itself but [`main_of`], once for a launch. In memory only (LF-7); a folder
//! never rides a log line.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kb_core::sessions::{FolderInGit, FolderProject, ProjectRule};

use super::wire::{RunnerReply, RunnerRequest, TermPlace};
use crate::routes::terms::{runner_for, TermItem};
use crate::state::KbHandles;

/// Most folders kept.
const MAX_KEPT: usize = 512;

/// Longest a launch waits to hear which repository its folder is in.
pub(crate) const LAUNCH_WAIT: Duration = Duration::from_millis(1500);

/// Longest the launch form waits for the same. It names the rules a launch will
/// take along, so it outlasts a first look at a slow disk (the runner gives each
/// 10 s); the launch after it finds the answer here.
pub(crate) const FORM_WAIT: Duration = Duration::from_secs(12);

/// The newest answer for each folder.
#[derive(Debug, Default)]
pub(crate) struct Places(Mutex<HashMap<String, TermPlace>>);

impl TermPlace {
    fn in_git<'a>(&'a self, cwd: &'a str) -> FolderInGit<'a> {
        match self.main.as_deref() {
            None => FolderInGit::Outside,
            Some(main) => FolderInGit::In {
                main,
                root: self.root.as_deref().unwrap_or(cwd),
            },
        }
    }
}

impl Places {
    fn held(&self) -> MutexGuard<'_, HashMap<String, TermPlace>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, cwd: &str, place: &TermPlace) {
        let mut held = self.held();
        if held.len() >= MAX_KEPT && !held.contains_key(cwd) {
            held.clear();
        }
        held.insert(cwd.to_string(), place.clone());
    }

    /// Keep what a list of the runner says of its folders.
    pub(crate) fn note(&self, items: &[TermItem]) {
        for item in items {
            if let (Some(cwd), Some(place)) = (&item.cwd, &item.place) {
                self.put(cwd, place);
            }
        }
    }

    /// `None`: nobody said yet, or the runner is from before the question.
    pub(crate) fn of(&self, cwd: &str) -> Option<TermPlace> {
        self.held().get(cwd).cloned()
    }

    /// The project of `cwd`, by the folder alone.
    pub(crate) fn project_of(&self, rule: &ProjectRule, cwd: &str) -> FolderProject {
        let place = self.of(cwd);
        let git = place.as_ref().map(|place| place.in_git(cwd));
        rule.of_folder(cwd, git.unwrap_or_default())
    }
}

/// The main folder of the repository `cwd` is in, for a launch: the known answer,
/// else the runner is asked. `None` when it is in none, and when nobody can say in
/// `wait`; a launch goes on either way.
pub(crate) async fn main_of(state: &Arc<KbHandles>, cwd: &str, wait: Duration) -> Option<String> {
    let places = &state.terminals.places;
    if let Some(known) = places.of(cwd) {
        return known.main;
    }
    let runner = runner_for(state).await;
    let ask = RunnerRequest::Place {
        cwd: cwd.to_string(),
    };
    let Ok(Ok(RunnerReply::Ok { data })) = tokio::time::timeout(wait, runner.call(&ask)).await
    else {
        tracing::debug!("the runner did not say which repository a folder is in");
        return None;
    };
    let place: TermPlace = serde_json::from_value(data).ok()?;
    places.put(cwd, &place);
    place.main
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy() -> TermPlace {
        TermPlace {
            main: Some("/w/My_App".to_string()),
            root: Some("/copies/login".to_string()),
            copy: Some("login".to_string()),
            branch: None,
        }
    }

    #[test]
    fn a_folder_is_named_by_what_the_runner_said_last() {
        let places = Places::default();
        let rule = ProjectRule::new(Vec::new(), Vec::new());
        let id = |cwd: &str| places.project_of(&rule, cwd).id;
        assert_eq!(id("/copies/login/web"), None);
        places.put("/copies/login/web", &copy());
        assert_eq!(id("/copies/login/web").as_deref(), Some("my-app"));
        places.put("/copies/login/web", &TermPlace::default());
        assert_eq!(id("/copies/login/web").as_deref(), Some("web"));
    }

    #[test]
    fn it_does_not_grow_without_end() {
        let places = Places::default();
        for n in 0..=MAX_KEPT {
            places.put(&format!("/w/{n}"), &copy());
        }
        assert!(places.held().len() <= MAX_KEPT);
        assert!(places.of(&format!("/w/{MAX_KEPT}")).is_some());
    }
}
