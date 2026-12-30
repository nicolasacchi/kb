//! Which daemon the verbs of a kb terminal talk to: `kb tell`, `kb idea`,
//! `kb group` and `kb dispatch`.
//!
//! An operator can keep the web terminals on a private daemon of their own
//! while memories, slate and captures live on another one
//! (docs/kb-term-install.md, "Terminals on a daemon of their own").
//! `KB_TERM_DAEMON_URL` names the first; every other verb keeps its address.
//! Unset, blank or equal to the daemon of the memories, nothing changes.
//!
//! The rules are those of the hooks (`hook_term_daemon_init` in
//! plugins/kb-memory/hooks/kb-hook-lib.sh and `termLane` in kb-omp.ts):
//! loopback only, no fallback to the other daemon, and the token of one daemon
//! never goes to the other. The one of the terminals is the first line of the
//! file `KB_TERM_TOKEN_FILE` names.

use anyhow::{bail, Result};
use std::path::Path;

/// The address the other verbs use when nothing names one.
pub(crate) const DEFAULT_DAEMON: &str = "http://127.0.0.1:4000";

/// Longest token file that is read; a token is far shorter.
const TOKEN_FILE_CAP: u64 = 4096;

/// The two addresses as the environment gives them.
#[derive(Debug, Clone, Default)]
pub(crate) struct TermEnv {
    /// `KB_TERM_DAEMON_URL`.
    pub term: Option<String>,
    /// `KB_DAEMON_URL`.
    pub main: Option<String>,
    /// `KB_TERM_TOKEN_FILE`.
    pub token_file: Option<String>,
}

impl TermEnv {
    pub(crate) fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        Self {
            term: var("KB_TERM_DAEMON_URL"),
            main: var("KB_DAEMON_URL"),
            token_file: var("KB_TERM_TOKEN_FILE"),
        }
    }

    /// The daemon of the memories, without a trailing slash.
    pub(crate) fn main_url(&self) -> &str {
        base(self.main.as_deref().unwrap_or(DEFAULT_DAEMON))
    }

    /// The daemon of the terminals, when it is another one.
    pub(crate) fn split(&self) -> Option<&str> {
        let term = base(self.term.as_deref()?);
        (!term.is_empty() && term != self.main_url()).then_some(term)
    }

    /// What the token file gives, seen beside the token of the other daemon.
    pub(crate) fn own_token(&self, shared: Option<&str>) -> OwnToken {
        match self.token_file.as_deref() {
            None => OwnToken::NotSet,
            Some(path) => read_own_token(Path::new(path), shared),
        }
    }
}

/// The token of the terminals' daemon, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OwnToken {
    /// No `KB_TERM_TOKEN_FILE`: a daemon on this host needs no token.
    NotSet,
    /// Not an absolute path of a readable file with a token on its first line.
    Unusable,
    /// The same value as the other daemon's token: withheld.
    SameAsShared,
    Token(String),
}

impl OwnToken {
    pub(crate) fn into_bearer(self) -> Option<String> {
        match self {
            OwnToken::Token(t) => Some(t),
            _ => None,
        }
    }
}

/// Where one verb goes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Lane {
    pub daemon: Option<String>,
    pub bearer: Option<String>,
}

fn base(url: &str) -> &str {
    url.trim_end_matches('/')
}

/// Whether `url` reaches the terminals' daemon at `term`, also under another
/// loopback name (`localhost` for `127.0.0.1`): the same port on this host.
fn is_term(url: &str, term: &str) -> bool {
    let port = |u: &str| reqwest::Url::parse(u.trim()).ok()?.port_or_known_default();
    base(url) == term || (acceptable(url) && acceptable(term) && port(url) == port(term))
}

/// Loopback, and nothing in it that would change where a joined path lands.
pub(crate) fn acceptable(url: &str) -> bool {
    !url.contains(['?', '#']) && crate::commands::recall_ctx::is_loopback_url(url)
}

fn read_own_token(path: &Path, shared: Option<&str>) -> OwnToken {
    use std::io::Read;
    let regular = std::fs::metadata(path).is_ok_and(|m| m.is_file());
    if !path.is_absolute() || !regular {
        return OwnToken::Unusable;
    }
    let mut text = String::new();
    let read =
        std::fs::File::open(path).and_then(|f| f.take(TOKEN_FILE_CAP).read_to_string(&mut text));
    let token = text.lines().next().unwrap_or("").trim();
    let shaped = (1..=512).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~+/=-".contains(&b));
    if read.is_err() || !shaped {
        OwnToken::Unusable
    } else if shared.and_then(|s| s.lines().next()).map(str::trim) == Some(token) {
        OwnToken::SameAsShared
    } else {
        OwnToken::Token(token.to_string())
    }
}

/// The address and token of one call. `explicit` is `--daemon`, `shared` the
/// token stored for the daemon of the memories. An explicit address wins, and
/// keeps the token it always had unless it IS the daemon of the terminals.
pub(crate) fn choose(
    explicit: Option<String>,
    shared: Option<String>,
    env: &TermEnv,
) -> Result<Lane> {
    let unchanged = |daemon, bearer| Ok(Lane { daemon, bearer });
    let Some(term) = env.split() else {
        return unchanged(explicit, shared);
    };
    if explicit
        .as_deref()
        .is_some_and(|url| base(url) == env.main_url() || !is_term(url, term))
    {
        return unchanged(explicit, shared);
    }
    if !acceptable(term) {
        if explicit.is_some() {
            return Ok(Lane {
                daemon: explicit,
                bearer: None,
            });
        }
        bail!("KB_TERM_DAEMON_URL is not a loopback address; nothing was sent");
    }
    Ok(Lane {
        daemon: Some(base(explicit.as_deref().unwrap_or(term)).to_string()),
        bearer: env.own_token(shared.as_deref()).into_bearer(),
    })
}

/// [`choose`] with the real environment.
pub(crate) fn resolve(explicit: Option<String>, shared: Option<String>) -> Result<Lane> {
    choose(explicit, shared, &TermEnv::from_env())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TERM: &str = "http://127.0.0.1:4010";

    fn env(term: Option<&str>, main: Option<&str>, token_file: Option<&Path>) -> TermEnv {
        TermEnv {
            term: term.map(str::to_string),
            main: main.map(str::to_string),
            token_file: token_file.map(|p| p.to_string_lossy().into_owned()),
        }
    }

    fn go(explicit: Option<&str>, e: &TermEnv) -> (Option<String>, Option<String>) {
        let lane = choose(
            explicit.map(str::to_string),
            Some("shared-tok".to_string()),
            e,
        )
        .unwrap();
        (lane.daemon, lane.bearer)
    }

    fn own(dir: &Path, text: &str) -> std::path::PathBuf {
        let p = dir.join("term-token");
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn one_daemon_changes_nothing() {
        let shared = Some("shared-tok".to_string());
        for e in [
            env(None, None, None),
            env(None, Some("https://kb.example"), None),
            env(Some("/"), None, None),
            env(Some("http://127.0.0.1:4000/"), None, None),
            env(
                Some("https://kb.example/"),
                Some("https://kb.example"),
                None,
            ),
        ] {
            assert_eq!(go(None, &e), (None, shared.clone()), "{e:?}");
            let named = "http://127.0.0.1:9/";
            assert_eq!(
                go(Some(named), &e),
                (Some(named.to_string()), shared.clone()),
                "{e:?}"
            );
        }
    }

    #[test]
    fn the_daemon_of_the_terminals_never_gets_the_other_token() {
        let t = tempfile::tempdir().unwrap();
        let there = (Some(TERM.to_string()), None);
        assert_eq!(go(None, &env(Some(TERM), None, None)), there);
        // Named by hand it is still that daemon.
        assert_eq!(
            go(Some("http://127.0.0.1:4010/"), &env(Some(TERM), None, None)),
            there
        );
        // Also under another name of this host.
        assert_eq!(
            go(Some("http://localhost:4010"), &env(Some(TERM), None, None)),
            (Some("http://localhost:4010".to_string()), None)
        );
        // Its own token, first line only.
        let file = own(t.path(), "term-tok\nrest\n");
        assert_eq!(
            go(None, &env(Some(TERM), None, Some(&file))),
            (Some(TERM.to_string()), Some("term-tok".to_string()))
        );
        // The same value as the other one, a bad shape, a directory, a relative
        // path and a missing file all give no token.
        for text in ["shared-tok\n", "two words\n", "\nterm-tok\n", ""] {
            let file = own(t.path(), text);
            assert_eq!(
                go(None, &env(Some(TERM), None, Some(&file))),
                there,
                "{text:?}"
            );
        }
        for p in [
            t.path(),
            Path::new("term-token"),
            Path::new("/nonexistent/t"),
        ] {
            assert_eq!(go(None, &env(Some(TERM), None, Some(p))), there, "{p:?}");
        }
    }

    #[test]
    fn another_daemon_named_by_hand_keeps_its_token_and_gets_no_new_one() {
        let t = tempfile::tempdir().unwrap();
        let file = own(t.path(), "term-tok\n");
        let e = env(Some(TERM), Some("https://kb.example"), Some(&file));
        assert_eq!(
            go(Some("https://kb.example"), &e),
            (
                Some("https://kb.example".to_string()),
                Some("shared-tok".to_string())
            )
        );
        // One port under two names: the daemon of the memories stays that.
        let e = env(Some("http://localhost:4000"), None, None);
        assert_eq!(
            go(Some("http://127.0.0.1:4000"), &e),
            (
                Some("http://127.0.0.1:4000".to_string()),
                Some("shared-tok".to_string())
            )
        );
    }

    #[test]
    fn an_address_off_this_host_is_refused_and_not_replaced() {
        for bad in [
            "https://term.example",
            "http://127.0.0.1@term.example",
            "http://127.0.0.1:4010#x",
            "http://127.0.0.1:4010?x=",
            "http://192.0.2.1:4010",
            "127.0.0.1:4010",
        ] {
            let e = env(Some(bad), None, None);
            let err = choose(None, Some("shared-tok".into()), &e).unwrap_err();
            assert!(err.to_string().contains("KB_TERM_DAEMON_URL"), "{bad}");
            assert!(!err.to_string().contains(bad), "{bad} is repeated");
            // Named by hand: the address asked for, and no token at all.
            assert_eq!(go(Some(bad), &e), (Some(bad.to_string()), None));
        }
    }
}
