//! Which Chromium there is on this host, and whether it can use its sandbox.
//! Nothing is ever downloaded, and none is started without its sandbox.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::doctor::{is_executable, resolve_on_path, run_with_timeout};

/// The names that are looked for on the `PATH`, in this order.
pub const NAMES: [&str; 4] = [
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
];

/// How long `--version` may take.
const VERSION_WAIT: Duration = Duration::from_secs(10);

/// A Chromium that was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The file.
    pub path: PathBuf,
    /// Its name and version, as it says them.
    pub program: String,
    /// Whether this host lets it use its sandbox.
    pub sandbox: Sandbox,
}

impl Found {
    /// The version in the form of the protocol, `Chrome/161.0.8219.4`.
    pub fn product(&self) -> String {
        let version = self.program.rsplit(' ').next().unwrap_or_default();
        format!("Chrome/{version}")
    }
}

/// Whether a browser can use its sandbox, as far as files can tell. Another way
/// to forbid it shows when the browser is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sandbox {
    /// It cannot.
    No,
    /// AppArmor allows it only to the programs it knows.
    Unsure,
    /// Nothing forbids it.
    Yes,
}

/// The files to look at: the one that was named and no other, else all of
/// [`NAMES`] that are on `path`.
fn candidates(named: Option<&Path>, path: &str) -> Vec<PathBuf> {
    match named {
        Some(named) if named.components().count() > 1 => {
            let named = Some(named.to_path_buf());
            named.into_iter().filter(|p| is_executable(p)).collect()
        }
        Some(named) => {
            let named = named.to_str().and_then(|name| resolve_on_path(name, path));
            named.into_iter().collect()
        }
        None => NAMES
            .iter()
            .filter_map(|name| resolve_on_path(name, path))
            .collect(),
    }
}

/// Name and version in what `--version` prints: the words up to the first that
/// begins with a digit. `None` for anything else.
pub fn program(printed: &str) -> Option<String> {
    let line = printed.lines().find(|l| !l.trim().is_empty())?;
    let mut words = Vec::new();
    for word in line.split_whitespace().take(8) {
        words.push(word);
        if word.starts_with(|c: char| c.is_ascii_digit()) {
            let said = words.join(" ");
            let plain = said.len() <= 80 && said.bytes().all(|b| (b' '..=b'~').contains(&b));
            return plain.then_some(said);
        }
    }
    None
}

/// Read from the switches of the kernel (`proc`) and from the helper beside the
/// program.
fn sandbox_of(browser: &Path, proc: &Path, root: bool) -> Sandbox {
    if root {
        return Sandbox::No;
    }
    if has_helper(browser) {
        return Sandbox::Yes;
    }
    let is = |name: &str, value: &str| {
        std::fs::read_to_string(proc.join("sys").join(name)).is_ok_and(|v| v.trim() == value)
    };
    if is("kernel/unprivileged_userns_clone", "0") || is("user/max_user_namespaces", "0") {
        Sandbox::No
    } else if is("kernel/apparmor_restrict_unprivileged_userns", "1") {
        Sandbox::Unsure
    } else {
        Sandbox::Yes
    }
}

fn has_helper(browser: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let real = std::fs::canonicalize(browser).unwrap_or_else(|_| browser.to_path_buf());
    // The program on the `PATH` is often a script; these are the folders of the
    // packages behind it.
    let beside = real.parent().map(Path::to_path_buf);
    let known = ["/usr/lib/chromium", "/usr/lib64/chromium-browser"].map(PathBuf::from);
    beside.into_iter().chain(known).any(|dir| {
        std::fs::metadata(dir.join("chrome-sandbox"))
            .is_ok_and(|m| m.uid() == 0 && m.mode() & 0o4000 != 0)
    })
}

/// Look for one. Starts a candidate once, for its version. The first that says
/// one is taken, those that surely have a sandbox before the others. One in
/// `refused` said itself that it has none. Blocking.
pub fn look(named: Option<&Path>, path: &str, proc: &Path, refused: &[PathBuf]) -> Option<Found> {
    let env: Vec<(String, String)> = [("PATH", path.to_string())]
        .into_iter()
        .chain(std::env::var("HOME").ok().map(|h| ("HOME", h)))
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    // SAFETY: `geteuid` has no preconditions.
    let root = unsafe { libc::geteuid() } == 0;
    let mut all: Vec<(Sandbox, PathBuf)> = candidates(named, path)
        .into_iter()
        .map(|file| match refused.contains(&file) {
            true => (Sandbox::No, file),
            false => (sandbox_of(&file, proc, root), file),
        })
        .collect();
    all.sort_by_key(|(sandbox, _)| std::cmp::Reverse(*sandbox));
    all.into_iter().find_map(|(sandbox, path)| {
        let (_, printed, _) = run_with_timeout(&path, &["--version"], &env, VERSION_WAIT)?;
        let program = program(&printed)?;
        Some(Found {
            path,
            program,
            sandbox,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_its_name_and_version_and_nothing_else() {
        for (printed, want) in [
            (
                "Chromium 161.0.8219.4 Arch Linux\n",
                Some("Chromium 161.0.8219.4"),
            ),
            (
                "\nGoogle Chrome 161.0.8219.4 \n",
                Some("Google Chrome 161.0.8219.4"),
            ),
            ("no version here", None),
            ("Chrom\u{1b}[31m 1.2", None),
            ("", None),
        ] {
            assert_eq!(program(printed).as_deref(), want, "{printed:?}");
        }
        let found = Found {
            path: PathBuf::from("/x"),
            program: "Google Chrome 161.0.1".to_string(),
            sandbox: Sandbox::Yes,
        };
        assert_eq!(found.product(), "Chrome/161.0.1");
    }

    #[test]
    fn a_kernel_that_forbids_the_sandbox_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let browser = dir.path().join("chromium");
        let has = |root| sandbox_of(&browser, dir.path(), root);
        assert_eq!(has(false), Sandbox::Yes, "a kernel without the switches");
        assert_eq!(has(true), Sandbox::No, "root never has one");
        for (name, bad, means) in [
            ("kernel/unprivileged_userns_clone", "0", Sandbox::No),
            ("user/max_user_namespaces", "0", Sandbox::No),
            (
                "kernel/apparmor_restrict_unprivileged_userns",
                "1",
                Sandbox::Unsure,
            ),
        ] {
            let file = dir.path().join("sys").join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, format!("{bad}\n")).unwrap();
            assert_eq!(has(false), means, "{name}");
            std::fs::remove_file(&file).unwrap();
        }
    }

    #[test]
    fn the_named_program_wins_and_a_missing_one_is_not_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for name in ["google-chrome", "chromium-browser", "mine"] {
            let file = dir.path().join(name);
            std::fs::write(&file, "").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = dir.path().to_str().unwrap();
        let at = |name: &str| dir.path().join(name);
        let both = [at("chromium-browser"), at("google-chrome")];
        assert_eq!(candidates(None, path), both);
        assert_eq!(candidates(Some(Path::new("mine")), path), [at("mine")]);
        assert_eq!(candidates(Some(&at("mine")), ""), [at("mine")]);
        assert!(candidates(Some(&at("gone")), path).is_empty());
        assert!(candidates(None, "/nowhere").is_empty());
    }

    /// Ubuntu has a `chromium-browser` that only says where the real one is.
    #[test]
    fn a_program_that_is_no_browser_is_passed_over() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for (name, says) in [
            ("chromium-browser", "it is in another package"),
            ("google-chrome", "Google Chrome 161.0.1"),
        ] {
            let file = dir.path().join(name);
            crate::write_script::write_script(&file, format!("#!/bin/sh\necho '{says}'\n"))
                .unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let found = look(None, dir.path().to_str().unwrap(), dir.path(), &[]).unwrap();
        assert_eq!(found.path, dir.path().join("google-chrome"));
        assert_eq!(found.program, "Google Chrome 161.0.1");
    }

    /// Where AppArmor knows Google's program and not the other one.
    #[test]
    fn one_that_found_no_sandbox_gives_way_to_the_next() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let [first, second] = ["chromium", "google-chrome"].map(|name| dir.path().join(name));
        for file in [&first, &second] {
            crate::write_script::write_script(file, "#!/bin/sh\necho 'Chromium 161.0.1'\n")
                .unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = dir.path().to_str().unwrap();
        let then = |refused: &[PathBuf]| look(None, path, dir.path(), refused).unwrap();
        assert_eq!(then(&[]).path, first);
        let next = then(std::slice::from_ref(&first));
        assert_eq!((next.path, next.sandbox), (second.clone(), Sandbox::Yes));
        assert_eq!(then(&[first, second]).sandbox, Sandbox::No);
    }
}
