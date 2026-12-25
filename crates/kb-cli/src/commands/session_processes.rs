//! Which processes of this user may be writing a session right now, read from
//! `/proc`.
//!
//! Best effort: a process of somebody else, or one that ends while it is looked
//! at, is skipped. This process and its parents never count: the command may
//! have been typed inside the very tool it asks about.

use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

/// omp runs helpers from its own binary, `omp __omp_worker_<what>`.
const OMP_HELPER: &str = "__omp_worker_";

pub(crate) struct Processes {
    root: PathBuf,
    uid: u32,
    /// This process and its parents.
    own: Vec<u32>,
}

impl Processes {
    /// The processes listed under `root` (`/proc`).
    pub(crate) fn under(root: &Path) -> Self {
        // SAFETY: takes no arguments and cannot fail.
        let uid = unsafe { libc::geteuid() };
        Self {
            root: root.to_path_buf(),
            uid,
            own: with_parents(root, std::process::id()),
        }
    }

    /// Is there a process list at all? Without one a "no" means nothing.
    pub(crate) fn are_listed(&self) -> bool {
        self.root.is_dir()
    }

    /// Does `tool` run in the kb terminal `term`?
    pub(crate) fn in_terminal(&self, tool: &str, term: &str) -> bool {
        let wanted = format!("KB_TERM_ID={term}");
        self.each().any(|p| {
            is_tool(&p, tool)
                && std::fs::read(p.join("environ"))
                    .is_ok_and(|env| env.split(|b| *b == 0).any(|v| v == wanted.as_bytes()))
        })
    }

    /// Does `tool` run with `folder` (canonical) as its working directory?
    pub(crate) fn in_folder(&self, tool: &str, folder: &Path) -> bool {
        self.each().any(|p| {
            is_tool(&p, tool) && std::fs::read_link(p.join("cwd")).is_ok_and(|cwd| cwd == folder)
        })
    }

    /// Has any process the session's file open, or a file in the folder of the
    /// same name beside it, where the tool keeps the rest of the session? One
    /// that is deleted but still open counts too.
    pub(crate) fn have_open(&self, session_file: &Path) -> bool {
        // `/proc` names the real file, not a link to it.
        let file = session_file
            .canonicalize()
            .unwrap_or_else(|_| session_file.to_path_buf());
        let stem = file.with_extension("");
        let stem = stem.as_os_str().as_bytes();
        self.each().any(|p| {
            let Ok(open) = std::fs::read_dir(p.join("fd")) else {
                return false;
            };
            open.flatten().any(|fd| {
                std::fs::read_link(fd.path()).is_ok_and(|to| {
                    to.as_os_str()
                        .as_bytes()
                        .strip_prefix(stem)
                        .is_some_and(|rest| matches!(rest.first(), Some(b'/' | b'.')))
                })
            })
        })
    }

    /// The folder of every process of this user but the own ones.
    fn each(&self) -> impl Iterator<Item = PathBuf> + '_ {
        std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(move |entry| {
                let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
                let mine = entry.metadata().is_ok_and(|m| m.uid() == self.uid);
                (mine && !self.own.contains(&pid)).then(|| entry.path())
            })
    }
}

fn with_parents(root: &Path, pid: u32) -> Vec<u32> {
    let mut chain = vec![pid];
    let mut at = pid;
    while let Some(parent) = parent_of(root, at) {
        if parent == 0 || chain.contains(&parent) {
            break;
        }
        chain.push(parent);
        at = parent;
    }
    chain
}

/// Field 4 of `stat`, counted after the last `)`: the command name before it
/// may hold spaces and parentheses.
fn parent_of(root: &Path, pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(root.join(pid.to_string()).join("stat")).ok()?;
    let after_name = &stat[stat.rfind(')')? + 1..];
    after_name.split_whitespace().nth(1)?.parse().ok()
}

/// Is this process `tool` itself, and not a helper of it? A helper has the same
/// name and the same environment, and one of them, omp's daemon, goes on after
/// the terminal it was first needed in is gone.
fn is_tool(process: &Path, tool: &str) -> bool {
    let Ok(line) = std::fs::read(process.join("cmdline")) else {
        return false;
    };
    let words: Vec<String> = line
        .split(|b| *b == 0)
        .take(3)
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .collect();
    if words.iter().any(|w| w.starts_with(OMP_HELPER)) {
        return false;
    }
    let runs = |at: usize, name: &str| {
        words
            .get(at)
            .is_some_and(|w| Path::new(w).file_name().is_some_and(|f| f == name))
    };
    std::fs::read_to_string(process.join("comm")).is_ok_and(|name| name.trim_end() == tool)
        || runs(0, tool)
        || ((runs(0, "node") || runs(0, "bun")) && runs(1, tool))
}

/// A `/proc` made of files, for the tests here and those of the callers.
#[cfg(test)]
pub(crate) mod fake {
    use std::os::unix::fs::symlink;
    use std::path::Path;

    /// A number no kernel gives out, so a fake is never the test itself.
    pub(crate) const PID: u32 = 5_000_000;

    /// Process `pid` with its words, its working directory and, when it runs in
    /// a kb terminal, that terminal.
    pub(crate) fn process(root: &Path, pid: u32, words: &[&str], cwd: &Path, term: Option<&str>) {
        let dir = root.join(pid.to_string());
        std::fs::create_dir_all(dir.join("fd")).unwrap();
        std::fs::write(dir.join("cmdline"), format!("{}\0", words.join("\0"))).unwrap();
        let term = term.map_or(String::new(), |t| format!("KB_TERM_ID={t}\0"));
        std::fs::write(dir.join("environ"), format!("HOME=/h\0{term}LANG=C\0")).unwrap();
        symlink(cwd, dir.join("cwd")).unwrap();
    }

    /// Let `pid` have `file` open; it need not exist.
    pub(crate) fn opens(root: &Path, pid: u32, file: &str) {
        symlink(file, root.join(pid.to_string()).join("fd/7")).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_that_outlives_its_terminal_is_not_the_tool() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, at) = (tmp.path(), Path::new("/w"));
        let helper = ["/b/omp", "__omp_worker_daemon"];
        fake::process(root, fake::PID, &helper, at, Some("t1"));
        fake::process(root, fake::PID + 1, &["bash", "omp"], at, Some("t1"));
        fake::process(root, fake::PID + 2, &["claude"], at, Some("t1"));
        // What an exiting process leaves: a folder nothing can be read from.
        std::fs::create_dir(root.join("5000003")).unwrap();
        let running = || Processes::under(root);
        assert!(!running().in_terminal("omp", "t1"));
        assert!(!running().in_folder("omp", at));
        let by_bun = ["bun", "/b/omp", "-r"];
        fake::process(root, fake::PID + 4, &by_bun, at, Some("t1"));
        assert!(running().in_terminal("omp", "t1"));
        assert!(running().in_folder("omp", at));
        assert!(!running().in_terminal("omp", "t"), "the whole id decides");
        assert!(!running().in_folder("omp", Path::new("/w/x")));
    }

    #[test]
    fn this_process_and_its_parents_never_count() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, at) = (tmp.path(), Path::new("/w"));
        let own = std::process::id();
        // Two numbers no other line here uses.
        let (shell, outer) = (own + 1, own + 2);
        for (pid, parent) in [(own, shell), (shell, outer), (outer, 0)] {
            fake::process(root, pid, &["omp"], at, Some("t1"));
            fake::opens(root, pid, "/s/a.jsonl");
            std::fs::write(
                root.join(pid.to_string()).join("stat"),
                format!("{pid} (a) b) S {parent} 1 1"),
            )
            .unwrap();
        }
        let running = Processes::under(root);
        assert!(!running.in_terminal("omp", "t1"));
        assert!(!running.in_folder("omp", at));
        assert!(!running.have_open(Path::new("/s/a.jsonl")));
    }

    #[test]
    fn an_open_file_counts_only_when_it_is_the_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let session = Path::new("/s/2026_a-1.jsonl");
        for (file, counts) in [
            ("/s/2026_a-1.jsonl", true),
            ("/s/2026_a-1/part.jsonl", true),
            ("/s/2026_a-1/.cold (deleted)", true),
            ("/s/2026_a-10.jsonl", false),
            ("/s/.cold (deleted)", false),
            ("socket:[1]", false),
        ] {
            let root = tmp.path().join(file.replace('/', "_"));
            fake::process(&root, fake::PID, &["sleep"], Path::new("/w"), None);
            fake::opens(&root, fake::PID, file);
            let running = Processes::under(&root);
            assert_eq!(running.have_open(session), counts, "{file}");
        }
    }
}
