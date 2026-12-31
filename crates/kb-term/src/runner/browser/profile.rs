//! Where the logins of a browser are: a new folder for each one that is deleted
//! when it closes, and one place for a project whose person said "remember".
//!
//! Below the cache folder of the user, 0700, with the mark that tells backup
//! programs to leave it out (`CACHEDIR.TAG`). kb's own backup never looks here.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use sha2::{Digest, Sha256};

const TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n\
# Browser logins of kb. They are never part of a backup.\n";

/// The folders of all browsers, and which terminal has the kept one of a project.
pub struct Profiles {
    dir: PathBuf,
    /// Project to terminal: who starts in the kept folder or will fill it.
    claims: Mutex<HashMap<String, String>>,
}

/// The folder of one browser.
pub struct Folder {
    /// The folder.
    pub path: PathBuf,
    project: String,
    /// It is the kept one itself.
    in_place: bool,
    /// Whether the logins stay when the browser closes.
    pub keep: bool,
}

/// The name of a project's folder: of the repository `cwd` is in, or of `cwd`.
/// A work tree of git counts as the repository it belongs to.
pub fn project_key(cwd: &Path) -> String {
    let real = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let root = real
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map_or_else(|| real.clone(), |dir| main_tree(dir).unwrap_or(dir.into()));
    let digest = Sha256::digest(root.as_os_str().as_encoded_bytes());
    hex::encode(&digest[..16])
}

/// The main tree of a linked work tree: its `.git` is a file that names
/// `<main>/.git/worktrees/<name>`.
fn main_tree(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join(".git")).ok()?;
    let linked = dir.join(text.strip_prefix("gitdir:")?.trim());
    let trees = linked.parent()?;
    let git = trees.parent()?;
    let ours = trees.file_name()? == "worktrees" && git.file_name()? == ".git";
    let main = git.parent().filter(|_| ours)?;
    std::fs::canonicalize(main).ok()
}

fn make(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

impl Profiles {
    /// The folders below `dir`. Nothing is made yet.
    pub fn new(dir: PathBuf) -> Self {
        Profiles {
            dir,
            claims: Mutex::default(),
        }
    }

    fn claims(&self) -> MutexGuard<'_, HashMap<String, String>> {
        self.claims.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn passing(&self) -> PathBuf {
        self.dir.join("passing")
    }

    fn kept(&self, project: &str) -> PathBuf {
        self.dir.join("kept").join(project)
    }

    /// Whether kept logins of `project` are on the disk.
    pub fn has_kept(&self, project: &str) -> bool {
        self.kept(project).is_dir()
    }

    /// Whether another terminal than `id` has the kept logins of `project`.
    pub fn elsewhere(&self, project: &str, id: &str) -> bool {
        self.claims().get(project).is_some_and(|by| by != id)
    }

    fn claim(&self, project: &str, id: &str) -> bool {
        self.claims()
            .entry(project.to_string())
            .or_insert_with(|| id.to_string())
            == id
    }

    /// A folder for a browser of terminal `id`: the kept one of its project,
    /// if there is one that nobody else has, or a new one.
    pub fn open(&self, project: &str, id: &str) -> io::Result<Folder> {
        make(&self.dir)?;
        std::fs::write(self.dir.join("CACHEDIR.TAG"), TAG)?;
        let in_place = self.has_kept(project) && self.claim(project, id);
        let path = if in_place {
            self.kept(project)
        } else {
            let new = crate::runner::ids::random_id().map_err(|_| io::ErrorKind::Other)?;
            self.passing().join(format!("{id}-{new}"))
        };
        make(&path)?;
        Ok(Folder {
            path,
            project: project.to_string(),
            in_place,
            keep: in_place,
        })
    }

    /// The file that says for whom a passing folder is to be kept. It is read
    /// only when the runner did not live to do it.
    fn note(folder: &Folder) -> PathBuf {
        folder.path.with_extension("keep")
    }

    /// Keep the logins of `folder` when it closes, or not. `false`: another
    /// terminal has those of this project.
    pub fn set_keep(&self, folder: &mut Folder, id: &str, keep: bool) -> io::Result<bool> {
        if keep && !self.claim(&folder.project, id) {
            return Ok(false);
        }
        if !folder.in_place {
            if keep {
                std::fs::write(Self::note(folder), &folder.project)?;
            } else {
                let _ = std::fs::remove_file(Self::note(folder));
                self.release(&folder.project, id);
            }
        }
        folder.keep = keep;
        Ok(true)
    }

    fn release(&self, project: &str, id: &str) {
        let mut claims = self.claims();
        if claims.get(project).is_some_and(|by| by == id) {
            claims.remove(project);
        }
    }

    /// The browser is closed: keep its folder, or delete it. Blocking.
    pub fn close(&self, folder: Folder, id: &str) -> io::Result<()> {
        let done = match (folder.keep, folder.in_place) {
            (true, true) => Ok(()),
            (true, false) => self.move_to_kept(&folder.path, &folder.project),
            (false, _) => remove(&folder.path),
        };
        let _ = std::fs::remove_file(Self::note(&folder));
        self.release(&folder.project, id);
        done
    }

    fn move_to_kept(&self, from: &Path, project: &str) -> io::Result<()> {
        let to = self.kept(project);
        make(&self.dir.join("kept"))?;
        remove(&to)?;
        std::fs::rename(from, to)
    }

    /// Delete the kept logins of `project`. `false`: another terminal has them.
    /// Blocking.
    pub fn forget(&self, project: &str, id: &str) -> io::Result<bool> {
        if !self.claim(project, id) {
            return Ok(false);
        }
        let done = remove(&self.kept(project));
        self.release(project, id);
        done.map(|()| true)
    }

    /// What an earlier runner left, read before any browser starts.
    pub fn leftovers(&self) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(self.passing()) else {
            return Vec::new();
        };
        entries.flatten().map(|e| e.path()).collect()
    }

    /// Put away what [`Profiles::leftovers`] named, once the browsers of the
    /// earlier runner have ended. Blocking.
    pub fn sweep(&self, leftovers: &[PathBuf]) {
        for dir in leftovers.iter().filter(|p| p.is_dir()) {
            let note = dir.with_extension("keep");
            let project = std::fs::read_to_string(&note)
                .ok()
                .filter(|p| p.len() == 32 && p.bytes().all(|b| b.is_ascii_hexdigit()))
                .filter(|p| !self.claims().contains_key(p));
            let _ = match project {
                Some(project) => self.move_to_kept(dir, &project),
                None => remove(dir),
            };
            let _ = std::fs::remove_file(note);
        }
        for note in leftovers.iter().filter(|p| !p.is_dir()) {
            let _ = std::fs::remove_file(note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn store() -> (tempfile::TempDir, Profiles) {
        let dir = tempfile::tempdir().unwrap();
        let store = Profiles::new(dir.path().join("browser"));
        (dir, store)
    }

    const P: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn logins_go_with_the_browser_unless_the_person_said_remember() {
        let (_dir, store) = store();
        let folder = store.open(P, "aaaa1111").unwrap();
        let path = folder.path.clone();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert!(store.dir.join("CACHEDIR.TAG").is_file());
        store.close(folder, "aaaa1111").unwrap();
        assert!(!path.exists() && !store.has_kept(P));

        let mut folder = store.open(P, "aaaa1111").unwrap();
        std::fs::write(folder.path.join("Cookies"), "c").unwrap();
        assert!(store.set_keep(&mut folder, "aaaa1111", true).unwrap());
        store.close(folder, "aaaa1111").unwrap();
        assert!(store.has_kept(P));
        assert!(store.leftovers().is_empty(), "no note stays behind");

        let folder = store.open(P, "bbbb2222").unwrap();
        assert!(folder.keep && folder.path.join("Cookies").is_file());
        let mode = std::fs::metadata(&folder.path)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn a_second_terminal_of_the_project_gets_a_folder_of_its_own() {
        let (_dir, store) = store();
        let mut first = store.open(P, "aaaa1111").unwrap();
        assert!(store.set_keep(&mut first, "aaaa1111", true).unwrap());
        let mut second = store.open(P, "bbbb2222").unwrap();
        assert!(store.elsewhere(P, "bbbb2222") && !store.elsewhere(P, "aaaa1111"));
        assert_ne!(first.path, second.path);
        assert!(!store.set_keep(&mut second, "bbbb2222", true).unwrap());
        assert!(!store.forget(P, "bbbb2222").unwrap());
        store.close(first, "aaaa1111").unwrap();
        assert!(store.has_kept(P));
        assert!(store.forget(P, "bbbb2222").unwrap());
        assert!(!store.has_kept(P));
    }

    #[test]
    fn what_a_dead_runner_left_is_deleted_or_kept_as_the_person_said() {
        let (_dir, store) = store();
        let gone = store.open(P, "aaaa1111").unwrap().path;
        let mut kept = store.open(P, "bbbb2222").unwrap();
        store.set_keep(&mut kept, "bbbb2222", true).unwrap();
        let next = Profiles::new(store.dir.clone());
        let left = next.leftovers();
        next.sweep(&left);
        assert!(!gone.exists() && !kept.path.exists());
        assert!(next.has_kept(P));
        assert!(next.leftovers().is_empty());
    }

    #[test]
    fn a_project_is_its_repository_and_a_work_tree_belongs_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        let tree = dir.path().join("tree");
        std::fs::create_dir_all(main.join(".git/worktrees/tree")).unwrap();
        std::fs::create_dir_all(main.join("apps/shop")).unwrap();
        std::fs::create_dir_all(tree.join("web")).unwrap();
        let link = format!("gitdir: {}\n", main.join(".git/worktrees/tree").display());
        std::fs::write(tree.join(".git"), link).unwrap();
        let key = project_key(&main);
        assert_eq!(key.len(), 32);
        assert_eq!(project_key(&main.join("apps/shop")), key);
        assert_eq!(project_key(&tree.join("web")), key);
        assert_ne!(project_key(dir.path()), key);
    }
}
