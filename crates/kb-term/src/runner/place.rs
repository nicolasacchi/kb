//! Where a folder stands in git: the MAIN folder of its repository, whether it
//! is a copy of it (a linked `git worktree`), and its branch.
//!
//! A terminal in a copy belongs to the project of the main folder. Only the host
//! can say which one that is, so the runner answers it for every terminal it
//! lists ([`Places`], the `place` of a `SessionInfo`) and for a folder where one
//! is about to start (the `place` op).
//!
//! **Git is asked as for a diff** ([`diff`](crate::runner::diff)): a fixed argv,
//! a cleared environment, one deadline. The folder is where git runs; nothing of
//! it is an argument, and no file of it is read.
//!
//! **A list never waits for the disk twice.** A folder is asked about when a
//! terminal starts in it, and again by a list once the answer is [`FRESH`] old,
//! behind its back. Only a folder nobody asked about yet holds a list, for at
//! most [`FIRST_WAIT`]. A look that fails says nothing: the last answer stays,
//! and without one the row has no `place`.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::runner::diff::Ctx;
use crate::runner::RunnerError;
use crate::wire::PlaceData;

/// How long an answer is taken as it is.
pub const FRESH: Duration = Duration::from_secs(300);

/// Between two looks at a folder that could not be read.
const RETRY: Duration = Duration::from_secs(60);

/// Longest a list waits for folders it asks about for the first time.
pub const FIRST_WAIT: Duration = Duration::from_secs(1);

/// Folders looked at side by side.
const AT_ONCE: usize = 8;

/// Most folders kept. A host has some tens of terminals.
const MAX_KEPT: usize = 512;

/// Where `cwd` stands. Blocking: run it off the async workers.
pub fn place_of(cwd: &Path) -> Result<PlaceData, RunnerError> {
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    place_of_in(cwd, &path_env)
}

/// [`place_of`] with an explicit `PATH` to look `git` up in.
pub fn place_of_in(cwd: &Path, path_env: &OsStr) -> Result<PlaceData, RunnerError> {
    if !cwd.is_absolute() || !cwd.is_dir() {
        return Err(RunnerError::NotFound("the folder is gone".to_string()));
    }
    let ctx = Ctx::new(cwd, path_env)
        .ok_or_else(|| RunnerError::NotFound("no git on this host".to_string()))?;
    place_in(&ctx)
}

/// [`place_of`] with the git calls of a request that is under way.
pub(super) fn place_in(ctx: &Ctx) -> Result<PlaceData, RunnerError> {
    let failed = || RunnerError::Io("git rev-parse failed".to_string());
    let out = ctx.ask(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
        "--show-toplevel",
    ])?;
    if out.code != Some(0) {
        let err = String::from_utf8_lossy(&out.stderr).to_lowercase();
        // A bare repository has no files to work on, so it is no place either.
        let none = ["not a git repository", "must be run in a work tree"];
        return if none.iter().any(|why| err.contains(why)) {
            Ok(PlaceData::default())
        } else {
            Err(failed())
        };
    }
    let said = String::from_utf8(out.stdout).map_err(|_| failed())?;
    // A git from before `--path-format` prints it back, and a path can hold a
    // line break: neither is three absolute paths.
    let paths: Vec<&str> = said.lines().collect();
    let &[own, common, root] = &paths[..] else {
        return Err(failed());
    };
    if !paths.iter().all(|p| p.starts_with('/')) {
        return Err(failed());
    }
    let main = main_folder(common);
    let head = ctx.ask(&["symbolic-ref", "--quiet", "HEAD"])?;
    let branch = std::str::from_utf8(&head.stdout).ok().map(str::trim);
    Ok(PlaceData {
        copy: main
            .filter(|_| own != common)
            .and_then(|_| root.rsplit('/').next())
            .map(str::to_string),
        // What is no main folder beside a `.git` (a bare repository with copies,
        // a git folder kept elsewhere) is named by the folder itself, as the
        // capture of a session does it.
        main: Some(main.unwrap_or(root).to_string()),
        root: Some(root.to_string()),
        branch: branch
            .and_then(|b| b.strip_prefix("refs/heads/"))
            .map(str::to_string),
    })
}

/// The folder whose `.git` every copy shares.
fn main_folder(common: &str) -> Option<&str> {
    common.strip_suffix("/.git").filter(|main| !main.is_empty())
}

struct Known {
    place: Option<PlaceData>,
    asked: Instant,
    /// The last look was answered.
    ok: bool,
}

impl Known {
    fn is_due(&self) -> bool {
        self.asked.elapsed() >= if self.ok { FRESH } else { RETRY }
    }
}

/// What is known of the folders of the terminals. In memory only.
#[derive(Default)]
pub struct Places {
    known: Mutex<HashMap<String, Known>>,
    /// Held by whoever asks, so that two lists ask once.
    asking: tokio::sync::Mutex<()>,
}

impl Places {
    fn known(&self) -> std::sync::MutexGuard<'_, HashMap<String, Known>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The last answer for `cwd`; `None` when there never was one.
    pub fn get(&self, cwd: &str) -> Option<PlaceData> {
        self.known().get(cwd)?.place.clone()
    }

    fn due(&self, mut cwds: Vec<String>) -> Vec<String> {
        cwds.sort_unstable();
        cwds.dedup();
        let known = self.known();
        cwds.retain(|cwd| known.get(cwd).is_none_or(Known::is_due));
        cwds
    }

    fn put(&self, cwd: String, said: Option<PlaceData>) {
        let mut known = self.known();
        if known.len() >= MAX_KEPT && !known.contains_key(&cwd) {
            known.clear();
        }
        let ok = said.is_some();
        let before = known.remove(&cwd).and_then(|k| k.place);
        let held = Known {
            place: said.or(before),
            asked: Instant::now(),
            ok,
        };
        known.insert(cwd, held);
    }

    async fn learn(&self, cwds: Vec<String>) {
        for some in cwds.chunks(AT_ONCE) {
            let looks: Vec<_> = some
                .iter()
                .map(|cwd| {
                    let at = cwd.clone();
                    tokio::task::spawn_blocking(move || place_of(Path::new(&at)))
                })
                .collect();
            for (cwd, look) in some.iter().zip(looks) {
                let said = look.await.ok().and_then(Result::ok);
                self.put(cwd.clone(), said);
            }
        }
    }

    /// Ask about the folders of a list whose answer is missing or old. It waits
    /// only while one of them was never asked about, and not for long.
    pub async fn refresh(self: &Arc<Self>, cwds: Vec<String>) {
        let due = self.due(cwds);
        if due.is_empty() {
            return;
        }
        let first = {
            let known = self.known();
            due.iter().any(|cwd| !known.contains_key(cwd))
        };
        let places = Arc::clone(self);
        let asked = tokio::spawn(async move {
            let _one = places.asking.lock().await;
            // Another list may have asked meanwhile.
            let due = places.due(due);
            places.learn(due).await;
        });
        if first {
            let _ = tokio::time::timeout(FIRST_WAIT, asked).await;
        }
    }

    /// Ask about `cwd` now, whatever is known: a terminal starts there.
    pub async fn look(&self, cwd: String) -> Option<PlaceData> {
        self.learn(vec![cwd.clone()]).await;
        self.get(&cwd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_folder_is_the_one_beside_its_git_folder() {
        assert_eq!(main_folder("/w/kb/.git"), Some("/w/kb"));
        for odd in ["/.git", "/w/bare.git", "/w/kb/.git/modules/sub", ".git"] {
            assert_eq!(main_folder(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_look_that_fails_keeps_the_last_answer_and_is_tried_again_sooner() {
        let places = Places::default();
        let kb = PlaceData {
            main: Some("/w/kb".to_string()),
            ..PlaceData::default()
        };
        places.put("/w/kb".to_string(), Some(kb.clone()));
        places.put("/w/kb".to_string(), None);
        assert_eq!(places.get("/w/kb"), Some(kb));
        places.put("/gone".to_string(), None);
        assert_eq!(places.get("/gone"), None);

        let asked_again = |cwd: &str, after: Duration| {
            if let Some(k) = places.known().get_mut(cwd) {
                k.asked = Instant::now().checked_sub(after).unwrap();
            }
            !places.due(vec![cwd.to_string()]).is_empty()
        };
        assert!(!asked_again("/gone", Duration::ZERO));
        assert!(asked_again("/gone", RETRY));
        places.put("/w/x".to_string(), Some(PlaceData::default()));
        assert!(!asked_again("/w/x", RETRY));
        assert!(asked_again("/w/x", FRESH));
        assert_eq!(places.due(vec!["/new".into(), "/new".into()]), ["/new"]);
    }

    /// The first list has the answer; one that is old is given at once.
    #[tokio::test]
    async fn a_list_waits_for_a_new_folder_only() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().to_str().unwrap().to_string();
        let places = Arc::new(Places::default());
        places.refresh(vec![cwd.clone()]).await;
        assert!(places.known().contains_key(&cwd));

        let old = PlaceData {
            main: Some("/was".to_string()),
            ..PlaceData::default()
        };
        places.put(cwd.clone(), Some(old.clone()));
        if let Some(k) = places.known().get_mut(&cwd) {
            k.asked = Instant::now().checked_sub(FRESH).unwrap();
        }
        let asking = places.asking.lock().await;
        places.refresh(vec![cwd.clone()]).await;
        assert_eq!(places.get(&cwd), Some(old));
        drop(asking);
    }
}
