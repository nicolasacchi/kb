//! `secret.toml`, and which provider it names.
//!
//! A file of its own beside `token` in the configuration folder of the CLI, not
//! `kb.toml`: that one belongs to the daemon, which may run in a container and
//! must never learn of keys. An agent's environment is not enough either: one
//! agent passes its settings on to what it runs, another does not.

use super::proton_pass::{self, ProtonPass};
use super::vault::{Fail, Result, Vault};
use serde::Deserialize;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE: &str = "secret.toml";

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Config {
    provider: String,
    pub vault: String,
    /// The limit for each call to the password manager.
    #[serde(rename = "timeout_secs")]
    timeout_secs: u64,
    /// What only this provider has.
    proton_pass: proton_pass::Config,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: "proton-pass".into(),
            vault: "Agents".into(),
            timeout_secs: 30,
            proton_pass: Default::default(),
        }
    }
}

impl Config {
    /// The configuration, and whether there is a file for it.
    pub fn load() -> Result<(Self, bool)> {
        let paths = kb_core::paths::KbPaths::new("default")
            .map_err(|e| Fail::Setup(format!("no configuration folder: {e}")))?;
        Self::read(&paths.config.join(FILE))
    }

    pub fn read(file: &Path) -> Result<(Self, bool)> {
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Self::default(), false))
            }
            Err(e) => return Err(Fail::Setup(format!("{}: {e}", file.display()))),
        };
        let wrong = |why: &str| Fail::Setup(format!("{}: {why}", file.display()));
        // Agents read this, and a token may stand in the wrong place: the line
        // number, and nothing of what the error quotes.
        let config: Self = toml::from_str(&text).map_err(|e| {
            let at = e.span().map_or(0, |s| s.start);
            let line = 1 + text.bytes().take(at).filter(|b| *b == b'\n').count();
            wrong(&format!(
                "around line {line} is a key that kb does not know, a value of the wrong kind, or \
                 something that is not TOML"
            ))
        })?;
        if config.vault.trim().is_empty() || config.timeout_secs == 0 {
            return Err(wrong("`vault` and `timeout_secs` cannot be empty or 0"));
        }
        Ok((config, true))
    }

    /// The password manager. A new provider is one more arm here, and one more
    /// table in [`Config`].
    pub fn open(&self, why: String) -> Result<Box<dyn Vault>> {
        let limit = Duration::from_secs(self.timeout_secs);
        match self.provider.as_str() {
            "proton-pass" => Ok(Box::new(ProtonPass {
                config: self.proton_pass.clone(),
                vault: self.vault.clone(),
                limit,
                why,
            })),
            _ => Err(Fail::Setup(format!(
                "{FILE}: kb does not know this `provider`; it has \"proton-pass\""
            ))),
        }
    }
}

/// `~/` in a path of the file.
pub fn expand(path: PathBuf) -> PathBuf {
    crate::commands::import::expand_tilde(path)
}

/// Whether `program` can be started: a path, or a name on PATH.
pub fn on_path(program: &Path) -> bool {
    let runs = |file: &Path| {
        file.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if program.components().count() > 1 {
        return runs(program);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| runs(&dir.join(program)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<(Config, bool)> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::fs::write(&file, text).unwrap();
        Config::read(&file)
    }

    #[test]
    fn without_a_file_the_defaults_hold() {
        let (config, there) = Config::read(Path::new("/nonexistent/secret.toml")).unwrap();
        assert!(!there);
        assert_eq!((config.vault.as_str(), config.timeout_secs), ("Agents", 30));
        assert!(config.open(String::new()).is_ok());
    }

    #[test]
    fn a_provider_has_its_own_table() {
        let (config, there) = read(
            "provider = \"proton-pass\"\nvault = \"Robots\"\ntimeout_secs = 5\n\
             [proton-pass]\nsession_dir = \"~/s\"\nkey_provider = \"fs\"\n",
        )
        .unwrap();
        assert!(there);
        assert_eq!((config.vault.as_str(), config.timeout_secs), ("Robots", 5));
        assert_eq!(config.proton_pass.key_provider.as_deref(), Some("fs"));
    }

    #[test]
    fn a_mistake_is_named_by_its_line_and_nothing_is_quoted() {
        for (text, line) in [
            ("[proton-pass]\ntoken = \"pst_fake\"\n", "line 2"),
            ("vault = \"a\"\n\ntimeout_secs = \"pst_fake\"\n", "line 3"),
            ("proton-pass = \"pst_fake\"\n", "line 1"),
            ("vault = \"a\"\npst_fake\n", "line 2"),
        ] {
            let Err(Fail::Setup(why)) = read(text) else {
                panic!("taken: {text}");
            };
            assert!(why.contains(line) && !why.contains("pst_fake"), "{why}");
        }
        let (config, _) = read("provider = \"pst_fake\"\n").unwrap();
        let Err(Fail::Setup(why)) = config.open(String::new()) else {
            panic!("an unknown provider was taken");
        };
        assert!(!why.contains("pst_fake"), "{why}");
        assert!(read("vault = \" \"\n").is_err());
    }
}
