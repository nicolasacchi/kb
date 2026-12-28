//! `kb doctor --hooks` rows that ask the kb-code daemon what the why-hook
//! would get from it. The hook fails open and says nothing, so a daemon that
//! is down, a refused token and a repo it cannot recognise all look like "no
//! provenance for this file". One row each:
//!
//! - `kb-code-reach`: `GET /api/repos` answers;
//! - `kb-code-auth`: it accepts what the hook sends;
//! - `kb-code-repo`: `--repo` is matched to a registered repo, by the rules of
//!   `kb-code-why.sh` (its header states them: change both together).
//!
//! The daemon address and the token are the hook's own (`KB_CODE_DAEMON_URL`,
//! `KB_CODE_TOKEN`, `KB_CODE_TOKEN_FILE`), read from the `env` block of
//! `~/.claude/settings.json`, which Claude Code gives its hooks, else from this
//! process's environment, which the agent may not share: every WARN says so.
//! The token is never printed. Read-only, one request.

use super::{git_common_dir, git_toplevel, run_git, HookCheck};
use std::path::{Path, PathBuf};

const REACH: &str = "kb-code-reach";
const AUTH: &str = "kb-code-auth";
const REPO: &str = "kb-code-repo";

const DEFAULT_URL: &str = "http://127.0.0.1:4747";

const TOKEN_FIX: &str = "set KB_CODE_TOKEN_FILE to a readable file holding the kb-code daemon's \
     token, where the agent's hooks see it (a daemon in a container does not count this host as \
     loopback)";

/// Ends every WARN: the answer is only as good as the values it was asked with.
const WHERE_READ: &str = "tested with the KB_CODE_* values of the env block in \
     ~/.claude/settings.json, then of this process; a project's settings or the agent's own shell \
     can differ";

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct Head {
    #[serde(default)]
    sha: Option<String>,
}

/// One row of kb-code's `GET /api/repos`; the rest of it is not needed.
#[derive(Debug, Clone, serde::Deserialize)]
struct RepoRow {
    name: String,
    path: String,
    #[serde(default)]
    head: Option<Head>,
}

impl RepoRow {
    fn sha(&self) -> Option<&str> {
        self.head
            .as_ref()?
            .sha
            .as_deref()
            .filter(|s| s.len() >= 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    }
}

#[derive(Debug, serde::Deserialize)]
struct ReposBody {
    repos: Vec<RepoRow>,
}

/// What the one request told us.
#[derive(Debug)]
enum Answer {
    Repos(Vec<RepoRow>),
    /// 401 or 403.
    Refused(u16),
    /// The configured token cannot be sent as a header.
    BadToken,
    Unreachable(String),
}

/// The hook's own rule: `KB_CODE_TOKEN`, else the file without line ends.
fn hook_token(value: Option<String>, file: Option<PathBuf>) -> Option<String> {
    value
        .filter(|t| !t.is_empty())
        .or_else(|| {
            Some(
                std::fs::read_to_string(file?)
                    .ok()?
                    .replace(['\r', '\n'], ""),
            )
        })
        .filter(|t| !t.is_empty())
}

/// What a hook started by Claude Code sees for `name`: the settings file's
/// `env` block replaces what the agent inherited, an empty value included.
fn hook_env(
    settings: Option<&serde_json::Value>,
    name: &str,
    process: Option<String>,
) -> Option<String> {
    settings
        .and_then(|s| s.get("env")?.get(name)?.as_str().map(str::to_string))
        .or(process)
        .filter(|v| !v.is_empty())
}

/// The three rows for `repo`.
pub(super) async fn why_hook_probe(
    repo: &Path,
    settings: Option<&serde_json::Value>,
) -> Vec<HookCheck> {
    let env = |name: &str| hook_env(settings, name, std::env::var(name).ok());
    let base = env("KB_CODE_DAEMON_URL").unwrap_or_else(|| DEFAULT_URL.to_string());
    let token = hook_token(
        env("KB_CODE_TOKEN"),
        env("KB_CODE_TOKEN_FILE").map(PathBuf::from),
    );
    let answer = ask(&base, token.as_deref()).await;
    let map = env("KB_CODE_REPO_MAP").unwrap_or_default();
    decide(&answer, token.is_some(), |repos| {
        Checkout::of(repo, repos).map(|c| c.find(&map, repos))
    })
}

async fn ask(base: &str, token: Option<&str>) -> Answer {
    let Ok(client) = crate::http::client_for_daemon(4, token, base) else {
        return Answer::BadToken;
    };
    let resp = match client.get(format!("{base}/api/repos")).send().await {
        Ok(r) => r,
        Err(e) if e.is_timeout() => return Answer::Unreachable("no answer in time".into()),
        Err(_) => return Answer::Unreachable("cannot connect".into()),
    };
    let status = resp.status();
    if matches!(status.as_u16(), 401 | 403) {
        return Answer::Refused(status.as_u16());
    }
    if !status.is_success() {
        return Answer::Unreachable(format!("it answers HTTP {}", status.as_u16()));
    }
    match resp.json::<ReposBody>().await {
        Ok(b) => Answer::Repos(b.repos),
        Err(_) => Answer::Unreachable("the answer is not kb-code's list of repos".into()),
    }
}

/// `find` is `None` outside a git work tree, else the repo the hook would use.
fn decide(
    answer: &Answer,
    has_token: bool,
    find: impl FnOnce(&[RepoRow]) -> Option<Option<String>>,
) -> Vec<HookCheck> {
    let unmatched = |why: &str| HookCheck::skip(REPO, format!("not checked: {why}"));
    let repos = match answer {
        Answer::Unreachable(why) => {
            return vec![
                HookCheck::warn(
                    REACH,
                    format!(
                        "the why-hook is silent: no kb-code daemon at the address it uses \
                         ({why}; {WHERE_READ})"
                    ),
                )
                .with_fix(
                    "start kb-code-server, or set KB_CODE_DAEMON_URL to its address where the \
                     agent's hooks see it (default http://127.0.0.1:4747)",
                ),
                HookCheck::skip(AUTH, "not checked: the kb-code daemon is unreachable"),
                unmatched("the kb-code daemon is unreachable"),
            ]
        }
        Answer::BadToken => {
            return vec![
                HookCheck::skip(REACH, "not checked: the token cannot be sent"),
                HookCheck::warn(
                    AUTH,
                    format!(
                        "the configured kb-code token is not a valid header value ({WHERE_READ})"
                    ),
                )
                .with_fix(TOKEN_FIX),
                unmatched("the token cannot be sent"),
            ]
        }
        Answer::Refused(code) => {
            let sent = if has_token {
                "to the configured token"
            } else {
                "and no token is configured"
            };
            return vec![
                HookCheck::pass(REACH, "the kb-code daemon answers"),
                HookCheck::warn(
                    AUTH,
                    format!(
                        "the why-hook is silent: the kb-code daemon answers HTTP {code} {sent} \
                         ({WHERE_READ})"
                    ),
                )
                .with_fix(TOKEN_FIX),
                unmatched("the daemon refused the request"),
            ];
        }
        Answer::Repos(r) => r,
    };
    let repo = match find(repos) {
        None => HookCheck::skip(REPO, "--repo is not a git work tree, nothing to match"),
        Some(Some(name)) => {
            HookCheck::pass(REPO, format!("this checkout is kb-code's repo `{name}`"))
        }
        Some(None) => HookCheck::warn(
            REPO,
            format!(
                "the why-hook is silent here: none of kb-code's {} repos can be told to be this \
                 checkout (no registered path, and none with the name of the main checkout's \
                 directory whose commit is in this history; {WHERE_READ})",
                repos.len()
            ),
        )
        .with_fix(
            "register the repo in kb-code.toml; if it is registered, `git fetch` here, or map it: \
             KB_CODE_REPO_MAP=<checkout path>=<repo name>",
        ),
    };
    vec![
        HookCheck::pass(REACH, "the kb-code daemon answers"),
        HookCheck::pass(AUTH, "the kb-code daemon accepts the hook's request"),
        repo,
    ]
}

/// What the hook learns about the checkout a file is in.
#[derive(Debug, Default)]
struct Checkout {
    /// `--repo` as given.
    here: PathBuf,
    work_tree: PathBuf,
    /// `None` when the common git dir is not a `.git` inside a checkout.
    main: Option<PathBuf>,
    /// Directory name of the main checkout, or of the bare repository.
    name: String,
    /// The commits of the registered repos called `name` that are an ancestor
    /// or a descendant of the HEAD of the work tree or of the main checkout.
    related: Vec<String>,
}

impl Checkout {
    fn of(repo: &Path, repos: &[RepoRow]) -> Option<Self> {
        let work_tree = git_toplevel(repo)?;
        let common = git_common_dir(repo)?;
        let main = (common.file_name().is_some_and(|n| n == ".git"))
            .then(|| common.parent().map(Path::to_path_buf))
            .flatten();
        let named = main.as_deref().unwrap_or(&common);
        let name = named
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = name.strip_suffix(".git").unwrap_or(&name).to_string();
        let tips: Vec<String> = ["HEAD^{commit}", "main-worktree/HEAD^{commit}"]
            .into_iter()
            .filter_map(|r| run_git(repo, "rev-parse", &["--verify", "--quiet", r]))
            .collect();
        // Only the namesakes: a fetched fork or a merged subtree has commits
        // here too, and is another repo.
        let related = repos
            .iter()
            .filter(|r| r.name == name)
            .filter_map(RepoRow::sha)
            .filter(|&sha| {
                tips.iter().any(|tip| {
                    run_git(repo, "merge-base", &[sha, tip.as_str()])
                        .is_some_and(|base| base == sha || base == *tip)
                })
            })
            .map(str::to_string)
            .collect();
        Some(Self {
            here: repo.to_path_buf(),
            work_tree,
            main,
            name,
            related,
        })
    }

    /// The hook's four rules, in its order.
    fn find(&self, map: &str, repos: &[RepoRow]) -> Option<String> {
        // 1. A registered path at the work tree, or between it and here.
        let inside = |r: &&RepoRow| {
            let p = Path::new(&r.path);
            self.work_tree == p
                || self.here == p
                || (self.here.starts_with(p) && p.starts_with(&self.work_tree))
        };
        if let Some(r) = repos
            .iter()
            .filter(inside)
            .max_by_key(|r| Path::new(&r.path).components().count())
        {
            return Some(r.name.clone());
        }
        // 2. The operator's own map.
        let pairs: Vec<(&Path, &str)> = map
            .split(':')
            .filter_map(|e| e.rsplit_once('='))
            .filter(|(p, _)| !p.is_empty())
            .map(|(p, n)| (Path::new(p), n))
            .collect();
        let mapped = |root: &Path| pairs.iter().find(|(p, _)| *p == root).map(|(_, n)| *n);
        if let Some(name) = mapped(&self.work_tree).or_else(|| mapped(self.main.as_deref()?)) {
            return only(repos.iter().filter(|r| r.name == name));
        }
        // 3. The main checkout is a registered path.
        if let Some(name) = self
            .main
            .as_deref()
            .and_then(|m| only(repos.iter().filter(|r| Path::new(&r.path) == m)))
        {
            return Some(name);
        }
        // 4. The main checkout's name AND its history.
        only(repos.iter().filter(|r| {
            r.name == self.name && r.sha().is_some_and(|s| self.related.iter().any(|p| p == s))
        }))
    }
}

/// The name of the one row there is; `None` for none and for several.
fn only<'a>(mut rows: impl Iterator<Item = &'a RepoRow>) -> Option<String> {
    let first = rows.next()?;
    rows.next().is_none().then(|| first.name.clone())
}

#[cfg(test)]
mod tests {
    use super::super::CheckStatus::{self, Pass, Skip, Warn};
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn row(name: &str, path: &str, sha: &str) -> RepoRow {
        RepoRow {
            name: name.into(),
            path: path.into(),
            head: Some(Head {
                sha: Some(sha.into()),
            }),
        }
    }

    /// A linked worktree of `/w/proj` with commit A in its history.
    fn worktree() -> Checkout {
        Checkout {
            here: "/trees/x".into(),
            work_tree: "/trees/x".into(),
            main: Some("/w/proj".into()),
            name: "proj".into(),
            related: vec![A.into()],
        }
    }

    fn statuses(rows: &[HookCheck]) -> Vec<(&str, CheckStatus)> {
        rows.iter().map(|c| (c.id.as_str(), c.status)).collect()
    }

    #[test]
    fn a_checkout_is_matched_by_path_map_or_name_with_history() {
        let w = worktree();
        let find = |map: &str, repos: &[RepoRow]| w.find(map, repos);
        // The registered path, of the work tree or of its main checkout.
        assert_eq!(find("", &[row("r", "/trees/x", B)]).as_deref(), Some("r"));
        assert_eq!(find("", &[row("r", "/w/proj/", B)]).as_deref(), Some("r"));
        // A container's path: the name and the history, neither alone.
        assert_eq!(
            find("", &[row("proj", "/srv/r", A)]).as_deref(),
            Some("proj")
        );
        assert_eq!(find("", &[row("r", "/srv/r", A)]), None);
        assert_eq!(find("", &[row("proj", "/srv/proj", B)]), None);
        let two = [row("proj", "/srv/a", A), row("fork", "/srv/b", A)];
        assert_eq!(find("", &two).as_deref(), Some("proj"));
        let two = [row("one", "/srv/a", A), row("two", "/srv/b", A)];
        assert_eq!(find("", &two), None);
        // The map wins over the commit, and a name nobody has is no match.
        let two = [row("one", "/srv/a", A), row("two", "/srv/b", B)];
        assert_eq!(find("/w/proj=two", &two).as_deref(), Some("two"));
        assert_eq!(
            find("/w/proj=two:/trees/x=one", &two).as_deref(),
            Some("one")
        );
        assert_eq!(find("/w/proj=nosuch", &two), None);
    }

    /// A worktree kept inside a registered checkout is not that checkout's
    /// own subdirectory, but it still belongs to it.
    #[test]
    fn a_nested_worktree_goes_through_its_main_checkout() {
        let mut w = worktree();
        w.here = "/w/proj/.trees/x".into();
        w.work_tree = w.here.clone();
        assert_eq!(w.find("", &[row("r", "/w/proj", B)]).as_deref(), Some("r"));
        w.main = Some("/elsewhere/other".into());
        assert_eq!(w.find("", &[row("r", "/w/proj", B)]), None);
    }

    #[test]
    fn each_failure_is_its_own_warn_with_a_fix() {
        let none = |_: &[RepoRow]| Some(None);
        let down = decide(&Answer::Unreachable("cannot connect".into()), true, none);
        assert_eq!(statuses(&down), [(REACH, Warn), (AUTH, Skip), (REPO, Skip)]);
        let refused = decide(&Answer::Refused(401), false, none);
        assert_eq!(
            statuses(&refused),
            [(REACH, Pass), (AUTH, Warn), (REPO, Skip)]
        );
        let repos = Answer::Repos(vec![row("r", "/srv/r", A)]);
        let lost = decide(&repos, true, none);
        assert_eq!(statuses(&lost), [(REACH, Pass), (AUTH, Pass), (REPO, Warn)]);
        for rows in [&down, &refused, &lost] {
            for c in rows.iter().filter(|c| c.status == Warn) {
                assert!(c.fix.is_some(), "{} has no fix", c.id);
            }
        }
        let found = decide(&repos, true, |_| Some(Some("r".into())));
        assert_eq!(found[2].status, Pass);
        let no_git = decide(&repos, true, |_| None);
        assert_eq!(no_git[2].status, Skip);
    }

    #[test]
    fn the_settings_env_block_wins_over_this_process() {
        let s = serde_json::json!({"env": {"SET": "agent", "EMPTY": "", "ODD": 1}});
        let shell = || Some("shell".to_string());
        let get = |name: &str, p| hook_env(Some(&s), name, p);
        assert_eq!(get("SET", shell()).as_deref(), Some("agent"));
        assert_eq!(get("EMPTY", shell()), None);
        assert_eq!(get("ODD", shell()).as_deref(), Some("shell"));
        assert_eq!(get("ABSENT", shell()).as_deref(), Some("shell"));
        assert_eq!(get("ABSENT", None), None);
        assert_eq!(hook_env(None, "SET", shell()).as_deref(), Some("shell"));
    }

    #[test]
    fn the_token_is_read_the_way_the_hook_reads_it() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("token");
        std::fs::write(&f, "from-file\r\n").unwrap();
        let file = || Some(f.clone());
        assert_eq!(
            hook_token(Some("env".into()), file()).as_deref(),
            Some("env")
        );
        assert_eq!(
            hook_token(Some(String::new()), file()).as_deref(),
            Some("from-file")
        );
        assert_eq!(hook_token(None, Some(t.path().join("absent"))), None);
        assert_eq!(hook_token(None, None), None);
    }
}
