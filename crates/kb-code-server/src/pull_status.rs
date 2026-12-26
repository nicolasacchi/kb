//! `GET /api/pulls?prs=owner/name/12,owner/name/15` (`kbc-pulls/1`): how the
//! named pull requests stand: open, merged or closed, and their checks in three
//! numbers. kb's terminals page asks for the ones the agents opened, whatever
//! repo each is in, so it names them by the forge project and not by a repo name
//! of this daemon.
//!
//! Like the session card it is on the credentialed doc-lens CORS set
//! (`router.rs`'s `doclens_read`), because kb's page is on another origin. It
//! carries titles, numbers, states and the names of failed checks: no paths, no
//! text of a pull request, no code.
//!
//! Only projects of configured repos are asked for, each with the credential of
//! its repo (`reviews::forge_access`). An answer is kept in memory for as long as
//! it can hardly change ([`keeps`]), so several open pages cost the forge what one
//! does. A pull request that cannot be read is named with the reason and fails
//! nothing else.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};

use crate::github::{CheckRunOut, GithubClient, GithubRepo};
use crate::reviews::{forge_access, ForgeAccess};
use crate::routes::{find_repo, ApiError};
use crate::state::SharedState;

/// The wire schema.
pub const SCHEMA: &str = "kbc-pulls/1";
/// Pull requests in one request.
pub const MAX_PULLS: usize = 60;
/// Names of failed checks that are told.
const MAX_FAILED_NAMES: usize = 3;
/// Pull requests asked of the forge at the same time.
const AT_ONCE: usize = 6;
/// Answers remembered; past it the old ones go.
const MAX_KEPT: usize = 500;
/// How long it is remembered which repo a project belongs to, or that none has it.
const HOME_KEEPS: Duration = Duration::from_secs(600);

const NOT_CONFIGURED: &str = "repo not configured here";

/// `owner/name` in lower case, as the forge compares it, and the number.
type Key = (String, u64);

#[derive(Debug, Deserialize)]
pub struct PullsParams {
    pub prs: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Checks {
    /// Also the skipped ones: nothing of them is awaited.
    pub passed: usize,
    pub failed: usize,
    pub running: usize,
    /// The first [`MAX_FAILED_NAMES`] that failed.
    pub failed_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pull {
    /// `owner/name`, as it was asked for.
    pub repo: String,
    pub number: u64,
    /// The name of the repo here, for links.
    pub code_repo: String,
    pub title: String,
    /// `open`, `merged` or `closed`.
    pub state: &'static str,
    pub draft: bool,
    /// The forge's own time (RFC 3339): of one that is merged or closed, not
    /// before that.
    pub updated_at: String,
    /// Of an open one; absent when they could not be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<Checks>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unread {
    pub repo: String,
    pub number: u64,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct PullsOut {
    pub schema: &'static str,
    pub pulls: Vec<Pull>,
    pub unread: Vec<Unread>,
}

/// What the forge said of one pull request.
type Answer = Result<Pull, String>;

/// The answers of the last minutes. In memory only.
#[derive(Default)]
pub struct PullBook {
    kept: Mutex<HashMap<Key, (Instant, Answer)>>,
    /// Which repo a project belongs to; `None`: no configured one.
    homes: Mutex<HashMap<String, (Instant, Option<String>)>>,
    /// Of two requests at the same time the second one finds what the first
    /// asked for.
    turn: tokio::sync::Mutex<()>,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// For how long `answer` is given again without asking.
fn keeps(answer: &Answer) -> Duration {
    Duration::from_secs(match answer {
        Ok(p) if p.state != "open" => 3600,
        Ok(p) if p.checks.as_ref().is_some_and(|c| c.running > 0) => 30,
        Ok(_) | Err(_) => 60,
    })
}

impl PullBook {
    fn answer(&self, key: &Key, now: Instant) -> Option<Answer> {
        let g = locked(&self.kept);
        let (at, answer) = g.get(key)?;
        (now.duration_since(*at) < keeps(answer)).then(|| answer.clone())
    }

    fn keep(&self, key: Key, now: Instant, answer: Answer) {
        let mut g = locked(&self.kept);
        if g.len() >= MAX_KEPT {
            g.retain(|_, (at, answer)| now.duration_since(*at) < keeps(answer));
        }
        g.insert(key, (now, answer));
    }

    fn home(&self, project: &str, now: Instant) -> Option<Option<String>> {
        let g = locked(&self.homes);
        let (at, name) = g.get(project)?;
        (now.duration_since(*at) < HOME_KEEPS).then(|| name.clone())
    }
}

/// One `owner/name/number`, as a project and a number.
fn parse_one(s: &str) -> Option<(String, u64)> {
    let (project, number) = s.rsplit_once('/')?;
    let (owner, name) = project.split_once('/')?;
    let ok = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && !part.starts_with(['.', '-'])
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    let number = number.parse().ok().filter(|n| *n > 0)?;
    (ok(owner) && ok(name)).then(|| (project.to_string(), number))
}

/// The pull requests asked for, each once. The error never repeats the input.
fn parse(prs: &str) -> Result<Vec<(String, u64)>, ApiError> {
    let mut asked: Vec<(String, u64)> = Vec::new();
    for one in prs.split(',').filter(|s| !s.is_empty()) {
        let one = parse_one(one)
            .ok_or_else(|| ApiError::bad_request("prs is a list of owner/name/number"))?;
        if !asked.contains(&one) {
            asked.push(one);
        }
    }
    if asked.len() > MAX_PULLS {
        return Err(ApiError::bad_request("too many pull requests"));
    }
    Ok(asked)
}

fn count(checks: &[CheckRunOut]) -> Checks {
    let of = |status: &str| checks.iter().filter(|c| c.status == status).count();
    Checks {
        passed: of("pass") + of("warn"),
        failed: of("fail"),
        running: of("pending"),
        failed_names: checks
            .iter()
            .filter(|c| c.status == "fail")
            .take(MAX_FAILED_NAMES)
            .map(|c| c.name.clone())
            .collect(),
    }
}

/// A repo of the config with its project on the forge.
struct Home {
    name: String,
    project: GithubRepo,
    client: GithubClient,
}

/// The project behind the repo `name` and the client that may read it, `None`
/// when it has no project on the forge, or why that cannot be told now.
async fn access(state: &SharedState, name: &str) -> Result<Option<Home>, String> {
    let Ok((repo, _)) = find_repo(state, name) else {
        return Ok(None);
    };
    match forge_access(state, repo).await {
        Ok(ForgeAccess::Ready { repo, client }) => Ok(Some(Home {
            name: name.to_string(),
            project: repo,
            client,
        })),
        Ok(ForgeAccess::Unavailable(reason)) => Err(reason),
        Err(_) => Ok(None),
    }
}

/// The homes of `projects` (in lower case). A repo is asked for its project only
/// when it is not known yet where one of them belongs. That none has it is
/// remembered only when every repo could be asked.
async fn homes(
    state: &SharedState,
    projects: HashSet<String>,
) -> HashMap<String, Result<Home, String>> {
    let book = &state.pulls;
    let now = Instant::now();
    let mut found = HashMap::new();
    let mut unknown: HashSet<String> = HashSet::new();
    for project in projects {
        match book.home(&project, now) {
            Some(None) => {}
            None => {
                unknown.insert(project);
            }
            Some(Some(name)) => {
                let home = access(state, &name).await;
                let home = home.and_then(|h| h.ok_or_else(|| NOT_CONFIGURED.to_string()));
                found.insert(project, home);
            }
        }
    }
    let mut unread: Option<String> = None;
    for repo in &state.repos {
        if unknown.is_empty() {
            break;
        }
        let home = match access(state, &repo.name).await {
            Ok(Some(home)) => home,
            Ok(None) => continue,
            Err(reason) => {
                unread.get_or_insert_with(|| {
                    format!("the configured repo {} cannot be read: {reason}", repo.name)
                });
                continue;
            }
        };
        let key = format!("{}/{}", home.project.owner, home.project.name).to_ascii_lowercase();
        if unknown.remove(&key) {
            locked(&book.homes).insert(key.clone(), (now, Some(home.name.clone())));
            found.insert(key, Ok(home));
        }
    }
    if let Some(reason) = unread {
        found.extend(unknown.into_iter().map(|p| (p, Err(reason.clone()))));
        return found;
    }
    let mut g = locked(&book.homes);
    if g.len() >= MAX_KEPT {
        g.clear();
    }
    g.extend(unknown.into_iter().map(|project| (project, (now, None))));
    drop(g);
    found
}

async fn ask(home: &Home, repo: &str, number: u64) -> Answer {
    let (owner, name) = (&home.project.owner, &home.project.name);
    let pull = home
        .client
        .get_pull(owner, name, number)
        .await
        .map_err(|e| e.to_string())?;
    let state = match (pull.merged, pull.state.as_str()) {
        (true, _) => "merged",
        (false, "open") => "open",
        (false, _) => "closed",
    };
    let checks = if state == "open" {
        let runs = home.client.list_checks(owner, name, &pull.head_sha).await;
        runs.ok().map(|runs| count(&runs))
    } else {
        None
    };
    Ok(Pull {
        repo: repo.to_string(),
        number,
        code_repo: home.name.clone(),
        title: pull.title,
        state,
        draft: pull.draft,
        updated_at: pull.updated_at,
        checks,
    })
}

/// `GET /api/pulls`.
pub async fn pulls_route(
    State(state): State<SharedState>,
    Query(p): Query<PullsParams>,
) -> Result<impl IntoResponse, ApiError> {
    let asked = parse(p.prs.as_deref().unwrap_or(""))?;
    let key = |(repo, number): &(String, u64)| (repo.to_ascii_lowercase(), *number);
    let book = &state.pulls;
    let turn = book.turn.lock().await;
    let now = Instant::now();
    let due: Vec<(String, u64)> = asked
        .iter()
        .filter(|one| book.answer(&key(one), now).is_none())
        .cloned()
        .collect();
    if !due.is_empty() {
        let projects = due.iter().map(|one| key(one).0).collect();
        let homes = Arc::new(homes(&state, projects).await);
        let answers: Vec<(Key, Answer)> = stream::iter(due)
            .map(|(repo, number)| {
                let homes = Arc::clone(&homes);
                async move {
                    let project = repo.to_ascii_lowercase();
                    let answer = match homes.get(&project) {
                        Some(Ok(home)) => ask(home, &repo, number).await,
                        Some(Err(reason)) => Err(reason.clone()),
                        None => Err(NOT_CONFIGURED.to_string()),
                    };
                    ((project, number), answer)
                }
            })
            .buffer_unordered(AT_ONCE)
            .collect()
            .await;
        let now = Instant::now();
        for (key, answer) in answers {
            book.keep(key, now, answer);
        }
    }
    drop(turn);

    let mut out = PullsOut {
        schema: SCHEMA,
        pulls: Vec::new(),
        unread: Vec::new(),
    };
    let now = Instant::now();
    for (repo, number) in asked {
        match book.answer(&key(&(repo.clone(), number)), now) {
            Some(Ok(pull)) => out.pulls.push(Pull { repo, ..pull }),
            Some(Err(reason)) => out.unread.push(Unread {
                repo,
                number,
                reason,
            }),
            None => out.unread.push(Unread {
                repo,
                number,
                reason: "not read".to_string(),
            }),
        }
    }
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repo that cannot be read now may be the home of any project no other
    /// repo has. One that has no project on the forge is not in the way.
    #[tokio::test]
    async fn a_repo_that_cannot_be_read_is_not_taken_for_an_absent_one() {
        let tmp = tempfile::tempdir().unwrap();
        let mut repos = Vec::new();
        let origin = "[remote \"origin\"]\n\turl = https://github.com/acme/widget.git\n";
        for (name, config) in [("local", ""), ("fixture", origin)] {
            let path = tmp.path().join(name);
            for dir in ["objects", "refs"] {
                std::fs::create_dir_all(path.join(".git").join(dir)).unwrap();
            }
            std::fs::write(path.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
            std::fs::write(path.join(".git/config"), config).unwrap();
            repos.push(crate::config::RepoEntry {
                name: name.into(),
                path,
                projects: Vec::new(),
            });
        }
        let cfg = crate::config::KbCodeConfig {
            repos,
            kb_daemon: crate::config::KbDaemonSection {
                enabled: false,
                url: Some("http://127.0.0.1:0".to_string()),
                token_file: None,
                public_url: None,
            },
            ..Default::default()
        };
        let paths = kb_core::paths::KbPaths::rooted_at(&tmp.path().join("state"), "kb-code");
        let state = crate::build_state_for_test(cfg, paths).await.unwrap();
        let ask = || {
            let projects = ["acme/widget", "other/project"].map(String::from);
            homes(&state, HashSet::from(projects))
        };

        state
            .store
            .exec_sql_for_test("ALTER TABLE review_stores RENAME TO hidden");
        let found = ask().await;
        for project in ["acme/widget", "other/project"] {
            let reason = found[project].as_ref().err().unwrap();
            assert!(reason.contains("cannot be read"), "{reason}");
        }

        state
            .store
            .exec_sql_for_test("ALTER TABLE hidden RENAME TO review_stores");
        let found = ask().await;
        assert_eq!(found["acme/widget"].as_ref().ok().unwrap().name, "fixture");
        assert!(!found.contains_key("other/project"));
        let kept = state.pulls.home("other/project", Instant::now());
        assert_eq!(kept, Some(None), "no repo has it, and that is remembered");
    }

    fn pull(state: &'static str, running: usize) -> Answer {
        Ok(Pull {
            repo: "acme/widget".into(),
            number: 7,
            code_repo: "widget".into(),
            title: "Add it".into(),
            state,
            draft: false,
            updated_at: "2026-12-25T10:00:00Z".into(),
            checks: (state == "open").then_some(Checks {
                passed: 1,
                failed: 0,
                running,
                failed_names: vec![],
            }),
        })
    }

    #[test]
    fn a_list_is_a_project_and_a_number_each_once() {
        let ok = |s: &str| parse(s).ok();
        let widget = |n| ("acme/widget.js".to_string(), n);
        assert_eq!(
            ok("acme/widget.js/7,acme/widget.js/12,acme/widget.js/7,"),
            Some(vec![widget(7), widget(12)])
        );
        assert_eq!(ok(""), Some(vec![]));
        for bad in [
            "7",
            "widget/7",
            "acme/widget",
            "acme/widget/0",
            "acme/widget/x",
            "acme/../7",
            "a/b/c/7",
            "acme/wid get/7",
            "/widget/7",
        ] {
            assert!(ok(bad).is_none(), "{bad}");
        }
        let many: Vec<String> = (1..=MAX_PULLS + 1).map(|n| format!("a/b/{n}")).collect();
        assert!(ok(&many.join(",")).is_none());
    }

    #[test]
    fn an_answer_is_kept_for_as_long_as_it_hardly_changes() {
        let book = PullBook::default();
        let key = |n: u64| ("acme/widget".to_string(), n);
        let start = Instant::now();
        let answers = [
            (1, pull("open", 2), 30),
            (2, pull("open", 0), 60),
            (3, pull("merged", 0), 3600),
            (4, Err("github rate-limited (403)".to_string()), 60),
        ];
        for (n, answer, secs) in answers {
            book.keep(key(n), start, answer.clone());
            let after = |s| book.answer(&key(n), start + Duration::from_secs(s));
            assert_eq!(after(secs - 1), Some(answer), "{n}");
            assert_eq!(after(secs), None, "{n}");
        }
    }

    #[test]
    fn skipped_checks_are_not_waited_for_and_failed_ones_are_named() {
        let run = |name: &str, status: &str| CheckRunOut {
            name: name.into(),
            status: status.into(),
            note: None,
            duration: None,
        };
        let runs = [
            run("build", "pass"),
            run("docs", "warn"),
            run("e2e", "pending"),
            run("a", "fail"),
            run("b", "fail"),
            run("c", "fail"),
            run("d", "fail"),
        ];
        let got = count(&runs);
        assert_eq!((got.passed, got.failed, got.running), (2, 4, 1));
        assert_eq!(got.failed_names, ["a", "b", "c"]);
    }
}
