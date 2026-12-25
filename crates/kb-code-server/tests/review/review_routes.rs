//! Phase G-server ("kb-code v2 — The Operable Reader," the review-workflow
//! endpoints) — end-to-end HTTP tests for `GET /api/merge-check`,
//! `GET /api/repo-state`, `GET /api/range-diff`, and the GitHub read
//! overlay (`GET /api/prs`, `GET /api/prs/{number}/comments`, `POST
//! /api/prs/fetch`), against a real daemon booted via
//! `serve_on_random_port_with_paths`. Mirrors `tests/time_routes.rs`'s own
//! conventions (`boot`-style helper, a real `git` fixture via
//! `std::process::Command`) rather than sharing them — this crate has no
//! `tests/support` module yet (see `tests/refs_diff_routes.rs`'s own doc
//! for why each e2e file duplicates this small helper set).
//!
//! The GitHub-API-calling routes (`prs`/`prs/{n}/comments`) are tested
//! against a LOCAL mock GitHub server (a bare axum router bound to
//! loopback, `mock_github_server` below — duplicated from `join::
//! kb_client::test_support::mock_kb_server`'s shape rather than imported:
//! that helper is `pub(crate)`, invisible to this crate-external
//! integration-test binary), redirected to via `[github] api_base` — no
//! test in this file ever reaches the real network.
//!
//! `TMPDIR` discipline: set `TMPDIR` in the environment before running
//! (the workspace CLAUDE.md build tips) — `tempfile::tempdir()` honours
//! it.

use crate::common::{git, init_repo};
use axum::routing::get;
use axum::{Json, Router};
use kb_code_server::config::{GithubSection, KbCodeConfig, KbDaemonSection, RepoEntry};
use kb_core::paths::KbPaths;
use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;
use tokio::net::TcpListener;
use tokio::sync::Mutex as AsyncMutex;

static SERIAL: AsyncMutex<()> = AsyncMutex::const_new(());

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn disabled_kb_daemon() -> KbDaemonSection {
    KbDaemonSection {
        enabled: false,
        url: Some("http://127.0.0.1:0".to_string()),
        token_file: None,
        public_url: None,
    }
}

async fn boot(cfg: KbCodeConfig) -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "kb-code");
    let (addr, _task) = kb_code_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve_on_random_port_with_paths");
    (tmp, format!("http://{addr}"))
}

async fn boot_with_repo(name: &str, path: &Path) -> (tempfile::TempDir, String) {
    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: name.to_string(),
            path: std::fs::canonicalize(path).unwrap(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        ..KbCodeConfig::default()
    };
    boot(cfg).await
}

/// Spin up a minimal axum server on an ephemeral loopback port — the
/// "mock GitHub API" every PR-lane test in this file uses instead of
/// depending on the real network. See the module doc.
async fn mock_github_server(router: Router) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (addr, handle)
}

// --- GET /api/merge-check --------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn merge_check_reports_clean_for_a_fast_forwardable_pair() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["branch", "feature"]);
    git(&dir, &["checkout", "-q", "feature"]);
    std::fs::write(dir.join("b.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature change"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let body: serde_json::Value = client
        .get(format!("{base}/api/merge-check"))
        .query(&[("repo", "fixture"), ("from", "main"), ("to", "feature")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["schema"], "merge-check/1");
    assert_eq!(body["clean"], true);
    assert_eq!(body["conflicts"].as_array().unwrap().len(), 0);
    assert_eq!(body["ahead"], 1);
    assert_eq!(body["behind"], 0);
    assert!(body["resolved"]["merge_base"].is_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn merge_check_reports_conflicts_for_two_branches_editing_the_same_line() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["branch", "feature"]);
    git(&dir, &["checkout", "-q", "feature"]);
    std::fs::write(dir.join("a.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature edits a"]);
    git(&dir, &["checkout", "-q", "main"]);
    std::fs::write(dir.join("a.txt"), "main\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "main edits a"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let body: serde_json::Value = client
        .get(format!("{base}/api/merge-check"))
        .query(&[("repo", "fixture"), ("from", "main"), ("to", "feature")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["clean"], false);
    let conflicts: Vec<&str> = body["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["path"].as_str().unwrap())
        .collect();
    assert_eq!(conflicts, vec!["a.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn merge_check_rejects_a_dash_prefixed_from_with_400() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "x\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{base}/api/merge-check"))
        .query(&[
            ("repo", "fixture"),
            ("from", "--output=/tmp/pwned"),
            ("to", "main"),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
}

// --- GET /api/repo-state ----------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repo_state_reports_none_for_an_ordinary_clean_repo() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "x\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let body: serde_json::Value = client
        .get(format!("{base}/api/repo-state"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["schema"], "repo-state/1");
    assert_eq!(body["op"], "none");
    assert_eq!(body["detail"], serde_json::json!({}));
    assert_eq!(body["conflicted"].as_array().unwrap().len(), 0);
    assert_eq!(body["dirty"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repo_state_reports_merge_op_and_conflicted_paths_during_a_real_conflict() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["branch", "feature"]);
    git(&dir, &["checkout", "-q", "feature"]);
    std::fs::write(dir.join("a.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature edits a"]);
    git(&dir, &["checkout", "-q", "main"]);
    std::fs::write(dir.join("a.txt"), "main\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "main edits a"]);

    // Start (and leave mid-flight) a real conflicting merge.
    let merge = Command::new("git")
        .arg("-C")
        .arg(&dir)
        .args(["merge", "feature"])
        .output()
        .unwrap();
    assert!(!merge.status.success(), "the merge must actually conflict");

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let body: serde_json::Value = client
        .get(format!("{base}/api/repo-state"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["op"], "merge");
    assert!(body["detail"]["head_sha"].is_string());
    let conflicted: Vec<&str> = body["conflicted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(conflicted, vec!["a.txt"]);
    assert_eq!(body["dirty"], true);

    // Cleanup: abort the merge so the fixture dir is left tidy.
    Command::new("git")
        .arg("-C")
        .arg(&dir)
        .args(["merge", "--abort"])
        .status()
        .unwrap();
}

// --- GET /api/range-diff -----------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn range_diff_reports_modified_and_added_across_a_real_rebase_amend() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("base.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    let base_sha = git_out(&dir, &["rev-parse", "HEAD"]);

    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "add a"]);
    git(&dir, &["tag", "topic-v1"]);

    git(&dir, &["checkout", "-q", "-b", "topic-v2", "topic-v1"]);
    git(&dir, &["commit", "--amend", "-q", "-m", "add a (amended)"]);
    std::fs::write(dir.join("c.txt"), "new\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "add c"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let old_range = format!("{base_sha}..topic-v1");
    let new_range = format!("{base_sha}..topic-v2");
    let body: serde_json::Value = client
        .get(format!("{base}/api/range-diff"))
        .query(&[
            ("repo", "fixture"),
            ("old", &old_range),
            ("new", &new_range),
        ])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["schema"], "range-diff/1");
    assert_eq!(body["truncated"], false);
    let pairs = body["pairs"].as_array().unwrap();
    assert_eq!(pairs.len(), 2);
    assert_eq!(pairs[0]["disposition"], "modified");
    assert_eq!(pairs[0]["old_subject"], "add a");
    assert!(pairs[0].get("new_subject").is_none());
    assert_eq!(pairs[1]["disposition"], "added");
    assert_eq!(pairs[1]["new_subject"], "add c");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn range_diff_rejects_a_dash_prefixed_old_with_400() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "x\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{base}/api/range-diff"))
        .query(&[
            ("repo", "fixture"),
            ("old", "--output=/tmp/pwned"),
            ("new", "main"),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
}

// --- GET /api/prs, GET /api/prs/{n}/comments (mocked GitHub API) ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prs_route_lists_open_prs_from_a_mocked_github_api() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widget.git",
        ],
    );

    let gh_router = Router::new().route(
        "/repos/acme/widget/pulls",
        get(|| async {
            Json(serde_json::json!([
                {
                    "number": 7,
                    "title": "Add feature",
                    "user": {"login": "octocat"},
                    "head": {"ref": "feature-branch"},
                    "base": {"ref": "main"},
                    "updated_at": "2024-01-01T00:00:00Z",
                    "draft": false
                }
            ]))
        }),
    );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let body: serde_json::Value = client
        .get(format!("{base}/api/prs"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["schema"], "prs/1");
    assert!(body.get("unavailable_reason").is_none());
    let prs = body["prs"].as_array().unwrap();
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[0]["number"], 7);
    assert_eq!(prs[0]["title"], "Add feature");
    assert_eq!(prs[0]["author"], "octocat");
    assert_eq!(prs[0]["head_ref"], "feature-branch");
    assert_eq!(prs[0]["base_ref"], "main");
    assert_eq!(prs[0]["draft"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prs_route_degrades_to_unavailable_reason_on_a_403_never_500s() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widget.git",
        ],
    );

    let gh_router = Router::new().route(
        "/repos/acme/widget/pulls",
        get(|| async { axum::http::StatusCode::FORBIDDEN }),
    );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{base}/api/prs"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "a github-side failure must never 500");
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["prs"].as_array().unwrap().len(), 0);
    assert!(body["unavailable_reason"]
        .as_str()
        .unwrap()
        // V76-R1c — a BARE 403 is `forbidden`; `rate-limited` needs
        // `X-RateLimit-Remaining: 0` (see `pr_status_degrades_the_live_half…`).
        .contains("forbidden"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prs_route_rejects_a_non_github_origin_with_400() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    git(
        &dir,
        &["remote", "add", "origin", "https://gitlab.com/a/b.git"],
    );

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{base}/api/prs"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pr_comments_route_merges_review_and_issue_comments() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widget.git",
        ],
    );

    let gh_router = Router::new()
        .route(
            "/repos/acme/widget/pulls/7/comments",
            get(|| async {
                Json(serde_json::json!([
                    {
                        "user": {"login": "reviewer"},
                        "body": "nit: rename this",
                        "path": "src/lib.rs",
                        "line": 42,
                        "created_at": "2024-01-01T00:00:00Z"
                    }
                ]))
            }),
        )
        .route(
            "/repos/acme/widget/issues/7/comments",
            get(|| async {
                Json(serde_json::json!([
                    {
                        "user": {"login": "author"},
                        "body": "thanks!",
                        "created_at": "2024-01-02T00:00:00Z"
                    }
                ]))
            }),
        );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let body: serde_json::Value = client
        .get(format!("{base}/api/prs/7/comments"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["schema"], "pr-comments/1");
    let comments = body["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0]["path"], "src/lib.rs");
    assert_eq!(comments[0]["line"], 42);
    assert!(
        comments[1].get("path").is_none(),
        "an issue comment has no path"
    );
    assert_eq!(comments[1]["author"], "author");
}

// --- POST /api/prs/fetch (a local bare repo acting as its own origin) -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prs_fetch_creates_the_refs_kbc_namespace_from_a_local_bare_origin() {
    let _guard = SERIAL.lock().await;

    // A bare repo standing in for "origin" — a real PR ref is simulated by
    // pushing straight to `refs/pull/<n>/head` (GitHub itself never lets a
    // client push there directly; this reproduces the same shape locally
    // with no network dependency).
    let bare_tmp = tempfile::tempdir().unwrap();
    let bare_dir = std::fs::canonicalize(bare_tmp.path())
        .unwrap()
        .join("origin.git");
    std::fs::create_dir_all(&bare_dir).unwrap();
    git(&bare_dir, &["init", "-q", "--bare", "-b", "main"]);

    let work_tmp = tempfile::tempdir().unwrap();
    let work_dir = std::fs::canonicalize(work_tmp.path()).unwrap();
    init_repo(&work_dir);
    std::fs::write(work_dir.join("a.txt"), "hello\n").unwrap();
    git(&work_dir, &["add", "-A"]);
    git(&work_dir, &["commit", "-q", "-m", "pr commit"]);
    let pr_sha = git_out(&work_dir, &["rev-parse", "HEAD"]);
    git(
        &work_dir,
        &[
            "push",
            "-q",
            bare_dir.to_str().unwrap(),
            "HEAD:refs/pull/42/head",
        ],
    );

    let repo_tmp = tempfile::tempdir().unwrap();
    let repo_dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&repo_dir);
    std::fs::write(repo_dir.join("base.txt"), "base\n").unwrap();
    git(&repo_dir, &["add", "-A"]);
    git(&repo_dir, &["commit", "-q", "-m", "base"]);
    git(
        &repo_dir,
        &["remote", "add", "origin", bare_dir.to_str().unwrap()],
    );

    let (_tmp, base) = boot_with_repo("fixture", &repo_dir).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{base}/api/prs/fetch"))
        .json(&serde_json::json!({ "repo": "fixture", "number": 42 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["repo"], "fixture");
    assert_eq!(body["number"], 42);
    assert_eq!(body["ref"], "refs/kbc/pr/42");
    assert_eq!(body["sha"], pr_sha);

    assert_eq!(
        git_out(&repo_dir, &["rev-parse", "--verify", "refs/kbc/pr/42"]),
        pr_sha
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prs_fetch_reports_a_clean_error_for_an_unknown_pr_number() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "x\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);
    // No `origin` remote configured at all — `git fetch origin` fails
    // cleanly (never a panic).

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{base}/api/prs/fetch"))
        .json(&serde_json::json!({ "repo": "fixture", "number": 999 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 500);
}

// --- GET /api/prs/{n}, /checks, /reviews (PRR-R2, mocked GitHub API) ------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pr_route_returns_full_detail_for_a_merged_pr() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widget.git",
        ],
    );

    let gh_router = Router::new().route(
        "/repos/acme/widget/pulls/7",
        get(|| async {
            Json(serde_json::json!({
                "number": 7,
                "title": "Add feature",
                "user": {"login": "octocat"},
                "head": {"ref": "feature-branch", "sha": "deadbeef"},
                "base": {"ref": "main"},
                "updated_at": "2024-01-01T00:00:00Z",
                "draft": false,
                "state": "closed",
                "merged": true,
                "labels": [{"name": "bug"}],
                "mergeable_state": "clean"
            }))
        }),
    );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let body: serde_json::Value = client
        .get(format!("{base}/api/prs/7"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["schema"], "pr-detail/1");
    assert!(body.get("unavailable_reason").is_none());
    assert_eq!(body["pr"]["number"], 7);
    assert_eq!(body["pr"]["state"], "closed");
    assert_eq!(body["pr"]["merged"], true);
    assert_eq!(body["pr"]["merge_state_status"], "clean");
    assert_eq!(body["pr"]["labels"][0], "bug");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pr_route_degrades_to_unavailable_reason_never_500s() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widget.git",
        ],
    );

    let gh_router = Router::new().route(
        "/repos/acme/widget/pulls/7",
        get(|| async { axum::http::StatusCode::NOT_FOUND }),
    );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{base}/api/prs/7"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "a github-side failure must never 500");
    let body: serde_json::Value = resp.json().await.unwrap();
    assert!(body["pr"].is_null());
    assert!(body["unavailable_reason"].is_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pr_checks_route_reports_normalized_checks_for_the_prs_head_sha() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widget.git",
        ],
    );

    let gh_router = Router::new()
        .route(
            "/repos/acme/widget/pulls/7",
            get(|| async {
                Json(serde_json::json!({
                    "number": 7,
                    "title": "Add feature",
                    "user": {"login": "octocat"},
                    "head": {"ref": "feature-branch", "sha": "deadbeef"},
                    "base": {"ref": "main"},
                    "updated_at": "2024-01-01T00:00:00Z",
                    "draft": false,
                    "state": "open",
                    "merged": false
                }))
            }),
        )
        .route(
            "/repos/acme/widget/commits/deadbeef/check-runs",
            get(|| async {
                Json(serde_json::json!({
                    "check_runs": [
                        {"name": "build", "status": "completed", "conclusion": "success"}
                    ]
                }))
            }),
        );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let body: serde_json::Value = client
        .get(format!("{base}/api/prs/7/checks"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["schema"], "pr-checks/1");
    let checks = body["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0]["name"], "build");
    assert_eq!(checks[0]["status"], "pass");
}

/// kb names a pull request by its project. What was asked a moment ago is not
/// asked again, and one that cannot be read does not hide the others.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pulls_route_tells_how_each_named_pull_request_stands() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    let origin = "https://github.com/acme/widget.git";
    git(&dir, &["remote", "add", "origin", origin]);

    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let pull = |number: u64, state: &'static str, merged: bool| {
        get(move || async move {
            ASKED.fetch_add(1, Ordering::SeqCst);
            Json(serde_json::json!({
                "number": number,
                "title": "Add feature",
                "user": {"login": "octocat"},
                "head": {"ref": "topic", "sha": "deadbeef"},
                "base": {"ref": "main"},
                "updated_at": "2026-12-25T10:00:00Z",
                "state": state,
                "merged": merged
            }))
        })
    };
    let gh_router = Router::new()
        .route("/repos/acme/widget/pulls/7", pull(7, "open", false))
        .route("/repos/acme/widget/pulls/8", pull(8, "closed", true))
        .route(
            "/repos/acme/widget/commits/deadbeef/check-runs",
            get(|| async {
                Json(serde_json::json!({
                    "check_runs": [
                        {"name": "build", "status": "completed", "conclusion": "success"},
                        {"name": "docs", "status": "completed", "conclusion": "skipped"},
                        {"name": "e2e", "status": "completed", "conclusion": "failure"},
                        {"name": "lint", "status": "in_progress"}
                    ]
                }))
            }),
        );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;
    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let ask = |prs: &'static str| {
        let req = client
            .get(format!("{base}/api/pulls"))
            .query(&[("prs", prs)]);
        async move {
            let resp = req.send().await.unwrap();
            let status = resp.status().as_u16();
            let body: serde_json::Value = resp.json().await.unwrap();
            (status, body)
        }
    };

    let prs = "Acme/widget/7,acme/widget/8,acme/widget/9,other/project/1";
    for _ in 0..2 {
        let (status, body) = ask(prs).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["schema"], "kbc-pulls/1");
        assert_eq!(
            body["pulls"],
            serde_json::json!([
                {"repo": "Acme/widget", "number": 7, "code_repo": "fixture",
                 "title": "Add feature", "state": "open", "draft": false,
                 "updated_at": "2026-12-25T10:00:00Z",
                 "checks": {"passed": 2, "failed": 1, "running": 1, "failed_names": ["e2e"]}},
                {"repo": "acme/widget", "number": 8, "code_repo": "fixture",
                 "title": "Add feature", "state": "merged", "draft": false,
                 "updated_at": "2026-12-25T10:00:00Z"}
            ])
        );
        let unread = body["unread"].as_array().unwrap();
        let of = |n: usize| (unread[n]["number"].as_u64(), unread[n]["reason"].as_str());
        assert_eq!(of(0), (Some(9), Some("github not found (404)")));
        assert_eq!(of(1), (Some(1), Some("repo not configured here")));
    }
    assert_eq!(ASKED.load(Ordering::SeqCst), 2, "each was asked for once");
    let (status, body) = ask("acme/wid get/7").await;
    assert_eq!(status, 400);
    assert!(!body.to_string().contains("wid get"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pr_reviews_route_reports_per_reviewer_state_and_decision() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widget.git",
        ],
    );

    let gh_router = Router::new()
        .route(
            "/repos/acme/widget/pulls/7/reviews",
            get(|| async {
                Json(serde_json::json!([
                    {"user": {"login": "alice"}, "state": "APPROVED", "submitted_at": "2024-01-01T00:00:00Z"}
                ]))
            }),
        )
        .route(
            "/repos/acme/widget/pulls/7/requested_reviewers",
            get(|| async { Json(serde_json::json!({"users": [{"login": "bob"}]})) }),
        );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let body: serde_json::Value = client
        .get(format!("{base}/api/prs/7/reviews"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["schema"], "pr-reviews/1");
    assert_eq!(body["reviewers"][0]["reviewer"], "alice");
    assert_eq!(body["reviewers"][0]["state"], "APPROVED");
    assert_eq!(body["requested_reviewers"][0], "bob");
    assert_eq!(body["review_decision"], "APPROVED");
}

// --- POST /api/reviews/pr (PRR-R2) ------------------------------------------
//
// Fixture note: `github_repo()` needs `origin` CONFIGURED as a
// `https://github.com/...` URL (so it resolves an owner/repo pair), while
// `fetch_pr_ref`'s actual `git fetch origin ...` needs `origin` to be
// REACHABLE. `git remote get-url origin` (the OLD `origin_url`
// implementation) applies `url.*.insteadOf` rewrites, which would make it
// report the rewritten (local) target instead of the configured github.com
// URL — `github.rs`'s own `origin_url` was switched to `git config --get
// remote.origin.url` (which does NOT apply the rewrite) specifically so
// this fixture shape works: `origin` is configured as a github.com URL,
// `insteadOf` transparently redirects the ACTUAL fetch to a local bare
// repo. See `github::tests::github_repo_resolves_the_configured_url_even_
// under_an_insteadof_rewrite` for the isolated unit-level proof.
// NOTE: returns BOTH tempdirs (`repo_tmp` AND `bare_tmp`) — the bare
// "origin" is fetched from lazily (only when the caller later hits `POST
// /api/reviews/pr`), so it must stay alive for the WHOLE test, not just
// this function's body. Dropping `bare_tmp` at the end of this function
// (the first version of this fixture's bug) deletes `origin.git` before
// the daemon ever fetches from it — a `TempDir`'s `Drop` removes its
// directory unconditionally, regardless of what still references its path
// by string.
fn fixture_pr_repo(
    pr_number: u32,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    std::path::PathBuf,
    String,
) {
    let bare_tmp = tempfile::tempdir().unwrap();
    let bare_dir = std::fs::canonicalize(bare_tmp.path())
        .unwrap()
        .join("origin.git");
    std::fs::create_dir_all(&bare_dir).unwrap();
    git(&bare_dir, &["init", "-q", "--bare", "-b", "main"]);

    let repo_tmp = tempfile::tempdir().unwrap();
    let repo_dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&repo_dir);
    std::fs::write(repo_dir.join("base.txt"), "base\n").unwrap();
    git(&repo_dir, &["add", "-A"]);
    git(&repo_dir, &["commit", "-q", "-m", "base"]);
    git(
        &repo_dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widget.git",
        ],
    );
    git(
        &repo_dir,
        &[
            "config",
            &format!("url.{}.insteadOf", bare_dir.to_str().unwrap()),
            "https://github.com/acme/widget.git",
        ],
    );

    // The PR branch shares history with `main` (so `merge-base` succeeds
    // once its ref is fetched back) — pushed to the bare "origin" as the
    // simulated PR ref (real GitHub never lets a client push directly to
    // `refs/pull/<n>/head`; this reproduces the same shape locally,
    // mirroring `github.rs`'s own `fetch_pr_ref_creates_the_refs_kbc_
    // namespace...` fixture).
    git(&repo_dir, &["checkout", "-q", "-b", "pr-branch"]);
    std::fs::write(repo_dir.join("feature.txt"), "feature\n").unwrap();
    git(&repo_dir, &["add", "-A"]);
    git(&repo_dir, &["commit", "-q", "-m", "pr commit"]);
    let pr_sha = git_out(&repo_dir, &["rev-parse", "HEAD"]);
    git(
        &repo_dir,
        &[
            "push",
            "-q",
            bare_dir.to_str().unwrap(),
            &format!("HEAD:refs/pull/{pr_number}/head"),
        ],
    );
    git(&repo_dir, &["checkout", "-q", "main"]);
    git(&repo_dir, &["branch", "-D", "pr-branch"]);

    (repo_tmp, bare_tmp, repo_dir, pr_sha)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_review_pr_binds_captures_ps1_and_enriches_metadata() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, pr_sha) = fixture_pr_repo(42);

    let gh_router = Router::new()
        .route(
            "/repos/acme/widget/pulls/42",
            get({
                let pr_sha = pr_sha.clone();
                move || {
                    let pr_sha = pr_sha.clone();
                    async move {
                        Json(serde_json::json!({
                            "number": 42,
                            "title": "Add feature",
                            "user": {"login": "octocat"},
                            "head": {"ref": "pr-branch", "sha": pr_sha},
                            "base": {"ref": "main"},
                            "updated_at": "2024-01-01T00:00:00Z",
                            "draft": false,
                            "state": "open",
                            "merged": false,
                            "labels": [{"name": "bug"}],
                            "mergeable_state": "clean"
                        }))
                    }
                }
            }),
        )
        .route(
            &format!("/repos/acme/widget/commits/{pr_sha}/check-runs"),
            get(|| async {
                Json(serde_json::json!({
                    "check_runs": [
                        {"name": "build", "status": "completed", "conclusion": "success"}
                    ]
                }))
            }),
        );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 42 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let body: serde_json::Value = resp.json().await.unwrap();

    assert_eq!(body["pr_number"], 42);
    assert_eq!(body["pr_repo_slug"], "acme/widget");
    assert_eq!(body["pr_head_sha"], pr_sha);
    assert_eq!(body["latest_ps"], 1);
    // Built via the ad-hoc `json!` macro (matching `create_review`/
    // `get_review`'s own convention elsewhere in `reviews.rs` — e.g.
    // `verdict_block`'s "always the key, null when absent" shape): an
    // absent reason is present-but-`null`, never an omitted key.
    assert!(
        body["pr_meta_unavailable_reason"].is_null(),
        "{}",
        body["pr_meta_unavailable_reason"]
    );
    assert_eq!(body["pr_meta"]["title"], "Add feature");
    assert_eq!(body["pr_meta"]["checks"][0]["status"], "pass");
    let id = body["id"].as_i64().unwrap();

    // The fetched ref really landed in the repo's own ref-db.
    assert_eq!(
        git_out(&dir, &["rev-parse", "--verify", "refs/kbc/pr/42"]),
        pr_sha
    );

    // GET /api/reviews/{id} reflects the bound review.
    let show: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(show["head_ref"], "refs/kbc/pr/42");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_review_pr_degrades_metadata_on_a_github_side_403_but_still_creates_the_review() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, _pr_sha) = fixture_pr_repo(43);

    let gh_router = Router::new().route(
        "/repos/acme/widget/pulls/43",
        get(|| async { axum::http::StatusCode::FORBIDDEN }),
    );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 43 }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        201,
        "a github-side metadata failure must never sink review creation"
    );
    let body: serde_json::Value = resp.json().await.unwrap();
    assert!(body["pr_meta"].is_null());
    assert_eq!(
        body["pr_meta_unavailable_reason"]["code"], "forbidden",
        "{body}"
    );
    assert!(
        body["pr_meta_unavailable_reason"]["hint"]
            .as_str()
            .unwrap()
            .len()
            >= 3,
        "{body}"
    );
    assert_eq!(body["latest_ps"], 1, "ps1 is still captured");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_review_pr_reports_no_credentials_on_a_404_without_a_token() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, _pr_sha) = fixture_pr_repo(45);

    let gh_router = Router::new().route(
        "/repos/acme/widget/pulls/45",
        get(|| async { axum::http::StatusCode::NOT_FOUND }),
    );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 45 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert!(body["pr_meta"].is_null());
    assert_eq!(
        body["pr_meta_unavailable_reason"]["code"], "no-credentials",
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_review_pr_gh_token_is_refused_off_loopback() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, _pr_sha) = fixture_pr_repo(46);

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .header("X-Forwarded-For", "8.8.8.8")
        .json(&serde_json::json!({
            "repo": "fixture",
            "pr_number": 46,
            "gh_token": "ghp_from_cli_must_not_leave_loopback",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        404,
        "the start-pr route is loopback-only; a CLI token off loopback is refused: {}",
        resp.text().await.unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_review_pr_reuses_an_open_binding() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, _pr_sha) = fixture_pr_repo(44);

    let gh_router = Router::new();
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();

    let first = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 44 }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 201, "{}", first.text().await.unwrap());
    let first_body: serde_json::Value = first.json().await.unwrap();
    let existing_id = first_body["id"].as_i64().unwrap();

    // V76-R1b: OPEN is idempotent (200 reuse), not a 409.
    let second = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 44 }))
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), 200, "{}", second.text().await.unwrap());
    let second_body: serde_json::Value = second.json().await.unwrap();
    assert_eq!(second_body["id"], existing_id);
    assert_eq!(second_body["reused"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_review_pr_closed_is_409_unless_on_closed_reopen_or_new() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, _pr_sha) = fixture_pr_repo(45);

    let gh_router = Router::new();
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();

    let first = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 45 }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 201, "{}", first.text().await.unwrap());
    let first_body: serde_json::Value = first.json().await.unwrap();
    let existing_id = first_body["id"].as_i64().unwrap();

    let close = client
        .patch(format!("{base}/api/reviews/{existing_id}"))
        .json(&serde_json::json!({ "state": "closed" }))
        .send()
        .await
        .unwrap();
    assert_eq!(close.status(), 200, "{}", close.text().await.unwrap());

    let refused = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 45 }))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 409);
    assert_eq!(
        refused.headers().get("content-type").unwrap(),
        "application/problem+json"
    );
    let refused_body: serde_json::Value = refused.json().await.unwrap();
    assert_eq!(
        refused_body["type"],
        kb_code_server::reviews::ERR_REVIEW_CLOSED
    );
    assert_eq!(refused_body["existing_review_id"], existing_id);
    assert!(refused_body["options"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "reopen"));
    assert!(refused_body["options"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "new"));

    let reopened = client
        .post(format!("{base}/api/reviews/pr"))
        .query(&[("on_closed", "reopen")])
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 45 }))
        .send()
        .await
        .unwrap();
    assert_eq!(reopened.status(), 200, "{}", reopened.text().await.unwrap());
    let reopened_body: serde_json::Value = reopened.json().await.unwrap();
    assert_eq!(reopened_body["id"], existing_id);
    assert_eq!(reopened_body["state"], "open");
    assert_eq!(reopened_body["reused"], true);

    let close2 = client
        .patch(format!("{base}/api/reviews/{existing_id}"))
        .json(&serde_json::json!({ "state": "closed" }))
        .send()
        .await
        .unwrap();
    assert_eq!(close2.status(), 200);

    let minted = client
        .post(format!("{base}/api/reviews/pr"))
        .query(&[("on_closed", "new")])
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 45 }))
        .send()
        .await
        .unwrap();
    assert_eq!(minted.status(), 201, "{}", minted.text().await.unwrap());
    let minted_body: serde_json::Value = minted.json().await.unwrap();
    let new_id = minted_body["id"].as_i64().unwrap();
    assert_ne!(new_id, existing_id);
    assert_eq!(minted_body["state"], "open");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_refs_list_and_gc_dry_run_vs_apply() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, pr_sha) = fixture_pr_repo(46);

    let gh_router = Router::new();
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;
    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();

    let created = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 46 }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 201, "{}", created.text().await.unwrap());
    let created_body: serde_json::Value = created.json().await.unwrap();
    let id = created_body["id"].as_i64().unwrap();

    let listed: serde_json::Value = client
        .get(format!("{base}/api/reviews/refs"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed["schema"], "review-refs/1");
    let refs = listed["refs"].as_array().unwrap();
    assert!(
        refs.iter()
            .any(|r| r["ref"] == "refs/kbc/pr/46" && r["status"] == "bound"),
        "{listed}"
    );
    assert!(
        refs.iter()
            .any(|r| { r["ref"] == format!("refs/kbc/review/{id}/ps1") && r["status"] == "bound" }),
        "{listed}"
    );

    git(&dir, &["update-ref", "refs/kbc/pr/99", &pr_sha]);

    let listed2: serde_json::Value = client
        .get(format!("{base}/api/reviews/refs"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let orphan = listed2["refs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["ref"] == "refs/kbc/pr/99")
        .expect("planted orphan");
    assert_eq!(orphan["status"], "orphan");

    let dry: serde_json::Value = client
        .post(format!("{base}/api/reviews/refs/gc"))
        .query(&[("repo", "fixture")])
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dry["dry_run"], true);
    assert!(
        dry["deleted"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "refs/kbc/pr/99"),
        "{dry}"
    );
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["show-ref", "--verify", "refs/kbc/pr/99"])
            .output()
            .unwrap()
            .status
            .success(),
        "dry-run must leave the orphan in place"
    );

    let applied: serde_json::Value = client
        .post(format!("{base}/api/reviews/refs/gc"))
        .query(&[("repo", "fixture"), ("dry_run", "0")])
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(applied["dry_run"], false);
    assert!(
        !Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["show-ref", "--verify", "refs/kbc/pr/99"])
            .output()
            .unwrap()
            .status
            .success(),
        "apply must delete the orphan"
    );
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["show-ref", "--verify", "refs/kbc/pr/46"])
            .output()
            .unwrap()
            .status
            .success(),
        "bound PR ref must survive gc"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_review_pr_reports_400_on_a_failed_fetch_and_writes_no_row() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "x\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);
    // No `origin` remote at all — the fetch fails cleanly, and (unlike
    // `/prs/fetch`'s own 500) this route maps that to 400 (design doc §2
    // row 1: "the git fetch ... is load-bearing (400 on failure)").

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 999 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);

    // No review was created.
    let list: serde_json::Value = client
        .get(format!("{base}/api/reviews"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(list["reviews"].as_array().unwrap().is_empty());
}

// --- GET/PUT /api/reviews/{id}/report (PRR-R2) ------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_report_get_defaults_to_null_put_replaces_wholesale_and_emits_generated_at() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.join("a.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();

    let create = client
        .post(format!("{base}/api/reviews"))
        .json(&serde_json::json!({"repo": "fixture", "head_ref": "feature", "base_ref": "main"}))
        .send()
        .await
        .unwrap();
    assert_eq!(create.status(), 201);
    let id = create.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    // GET before any report exists.
    let before: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}/report"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(before["report"].is_null());

    // PUT — generated_at is server-stamped, overwriting the client-supplied
    // value (`1`) rather than merging it in.
    let put = client
        .put(format!("{base}/api/reviews/{id}/report"))
        .json(&serde_json::json!({
            "schema": "kbc-review-report/1",
            "summary": "Looks good, one blocker",
            "risk_score": 4,
            "generated_at": 1,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        put.status(),
        200,
        "{}",
        put.text().await.unwrap_or_default()
    );
    let put_body: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}/report"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(put_body["summary"], "Looks good, one blocker");
    assert_eq!(put_body["risk_score"], 4);
    assert_ne!(
        put_body["generated_at"], 1,
        "generated_at is server-stamped, not client-supplied"
    );
    assert!(put_body["generated_at"].as_i64().unwrap() > 1);

    // A SECOND put wholesale-replaces (never merges) — the first put's
    // `risk_score`/`schema` fields do not survive if omitted.
    let second = client
        .put(format!("{base}/api/reviews/{id}/report"))
        .json(&serde_json::json!({"summary": "x"}))
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), 200);
    let after: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}/report"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after["summary"], "x");
    assert!(
        after.get("risk_score").is_none(),
        "wholesale replace must drop fields the second PUT omitted"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_report_put_folds_a_nested_generator_verdict_into_flat_fields() {
    // V70-A3X — the operator's report GENERATOR writes a nested
    // `verdict: {headline, body}`; the SPA's Report tab reads the FLAT
    // `verdict_headline`/`verdict_body` fields. Before this fix, a
    // generator-authored report was stored opaquely and silently degraded
    // to "Unset" on read.
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.join("a.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let create = client
        .post(format!("{base}/api/reviews"))
        .json(&serde_json::json!({"repo": "fixture", "head_ref": "feature", "base_ref": "main"}))
        .send()
        .await
        .unwrap();
    let id = create.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    let put = client
        .put(format!("{base}/api/reviews/{id}/report"))
        .json(&serde_json::json!({
            "verdict": {"headline": "Ships it", "body": "Clean diff, no blockers."},
            "summary": "Looks good",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        put.status(),
        200,
        "{}",
        put.text().await.unwrap_or_default()
    );
    let put_body: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}/report"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(put_body.get("verdict").is_none(), "body: {put_body}");
    assert_eq!(put_body["verdict_headline"], "Ships it");
    assert_eq!(put_body["verdict_body"], "Clean diff, no blockers.");
    assert_eq!(put_body["summary"], "Looks good");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_report_put_400s_problem_json_on_an_unknown_field() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.join("a.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let create = client
        .post(format!("{base}/api/reviews"))
        .json(&serde_json::json!({"repo": "fixture", "head_ref": "feature", "base_ref": "main"}))
        .send()
        .await
        .unwrap();
    let id = create.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    let resp = client
        .put(format!("{base}/api/reviews/{id}/report"))
        .json(&serde_json::json!({"summary": "ok", "totally_made_up_field": 1}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
    assert_eq!(
        resp.headers().get("content-type").unwrap(),
        "application/problem+json"
    );
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["type"], "urn:kb:errors:report-shape");
    assert_eq!(body["status"], 400);
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .contains("totally_made_up_field"),
        "detail must name the offending key: {body}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_report_put_400s_on_a_review_with_zero_patchsets() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.join("a.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature"]);

    let (daemon_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();

    // `POST /api/reviews` always captures ps1 — a true zero-patchset review
    // is only reachable by inserting the row directly, mirroring
    // `local_review_routes.rs`'s own `verdict_zero_patchset_is_400`
    // precedent for the exact same store-level gap.
    let db = daemon_tmp.path().join("state/kb-code/index.db");
    let store = kb_code_server::store::Store::open(&db).unwrap();
    let id = store
        .create_review("fixture", None, "main", "feature", None, 1)
        .unwrap();
    drop(store);

    let resp = client
        .put(format!("{base}/api/reviews/{id}/report"))
        .json(&serde_json::json!({"summary": "x"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400, "{}", resp.text().await.unwrap());
}

// --- GET /api/reviews/{id}/artifact (PRR-R2) --------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_artifact_reports_hint_null_when_unset() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.join("a.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();

    let create = client
        .post(format!("{base}/api/reviews"))
        .json(&serde_json::json!({"repo": "fixture", "head_ref": "feature", "base_ref": "main"}))
        .send()
        .await
        .unwrap();
    let id = create.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    let body: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}/artifact"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(body["hint"].is_null());
    assert_eq!(body["verified"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_artifact_reports_unavailable_when_kb_daemon_is_disabled() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.join("a.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();

    let create = client
        .post(format!("{base}/api/reviews"))
        .json(&serde_json::json!({"repo": "fixture", "head_ref": "feature", "base_ref": "main"}))
        .send()
        .await
        .unwrap();
    let id = create.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    // Set the hint via PATCH (loopback, design doc §2 row 6) before
    // verifying it — the PATCH response itself echoes the hint pair.
    let patch = client
        .patch(format!("{base}/api/reviews/{id}"))
        .json(&serde_json::json!({"artifact_hint_kb": "platform", "artifact_hint_id": "abc123"}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        patch.status(),
        200,
        "{}",
        patch.text().await.unwrap_or_default()
    );
    let patch_body: serde_json::Value = client
        .patch(format!("{base}/api/reviews/{id}"))
        .json(&serde_json::json!({"artifact_hint_kb": "platform", "artifact_hint_id": "abc123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patch_body["artifact_hint_kb"], "platform");
    assert_eq!(patch_body["artifact_hint_id"], "abc123");

    let body: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}/artifact"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // `disabled_kb_daemon()` (this file's fixture default) means
    // `KbClient::doc_meta` fails with `KbClientError::Disabled` — an
    // honest degrade, never a 500.
    assert_eq!(body["hint"]["kb"], "platform");
    assert_eq!(body["hint"]["id"], "abc123");
    assert_eq!(body["verified"], false);
    assert!(body["unavailable_reason"].is_string());
}

// --- PRR-R4: additive PR-binding/report fields on GET /reviews[/{id}] ------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn additive_pr_binding_and_report_fields_are_null_on_a_plain_unbound_review() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.join("a.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let create = client
        .post(format!("{base}/api/reviews"))
        .json(&serde_json::json!({"repo": "fixture", "head_ref": "feature", "base_ref": "main"}))
        .send()
        .await
        .unwrap();
    assert_eq!(create.status(), 201);
    let id = create.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    let show: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // Pre-existing fields still present (additive-only contract).
    assert_eq!(show["id"], id);
    assert_eq!(show["repo"], "fixture");
    // New fields are honestly null/false, never fabricated.
    assert!(show["pr_number"].is_null());
    assert!(show["pr_repo_slug"].is_null());
    assert!(show["pr_head_sha"].is_null());
    assert!(show["pr_meta"].is_null());
    assert!(show["pr_meta_fetched_at"].is_null());
    assert!(show["artifact_hint_kb"].is_null());
    assert!(show["artifact_hint_id"].is_null());
    assert_eq!(show["has_report"], false);
    assert!(show["report_risk_score"].is_null());

    let list: serde_json::Value = client
        .get(format!("{base}/api/reviews"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let row = &list["reviews"].as_array().unwrap()[0];
    assert_eq!(row["id"], id);
    assert!(row["pr_number"].is_null());
    assert_eq!(row["has_report"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn additive_pr_binding_and_report_fields_reflect_a_bound_review_with_a_report() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, pr_sha) = fixture_pr_repo(50);

    let gh_router = Router::new()
        .route(
            "/repos/acme/widget/pulls/50",
            get({
                let pr_sha = pr_sha.clone();
                move || {
                    let pr_sha = pr_sha.clone();
                    async move {
                        Json(serde_json::json!({
                            "number": 50,
                            "title": "Add feature",
                            "user": {"login": "octocat"},
                            "head": {"ref": "pr-branch", "sha": pr_sha},
                            "base": {"ref": "main"},
                            "updated_at": "2024-01-01T00:00:00Z",
                            "draft": false,
                            "state": "open",
                            "merged": false,
                            "labels": [],
                            "mergeable_state": "clean"
                        }))
                    }
                }
            }),
        )
        .route(
            &format!("/repos/acme/widget/commits/{pr_sha}/check-runs"),
            get(|| async { Json(serde_json::json!({ "check_runs": [] })) }),
        );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 50 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let id = resp.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    let put = client
        .put(format!("{base}/api/reviews/{id}/report"))
        .json(&serde_json::json!({"summary": "ok", "risk_score": 3}))
        .send()
        .await
        .unwrap();
    assert_eq!(put.status(), 200);

    let show: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(show["pr_number"], 50);
    assert_eq!(show["pr_repo_slug"], "acme/widget");
    assert_eq!(show["pr_head_sha"], pr_sha);
    assert_eq!(show["pr_meta"]["title"], "Add feature");
    assert_eq!(show["has_report"], true);
    assert_eq!(show["report_risk_score"], 3);

    let list: serde_json::Value = client
        .get(format!("{base}/api/reviews"))
        .query(&[("repo", "fixture")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let row = list["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .unwrap();
    assert_eq!(row["pr_number"], 50);
    assert_eq!(row["has_report"], true);
    assert_eq!(row["report_risk_score"], 3);
}

// --- PRR-R4: GET /api/reviews/{id}/pr-status --------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pr_status_400s_when_the_review_is_not_pr_bound() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.join("a.txt"), "feature\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "feature"]);

    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();
    let create = client
        .post(format!("{base}/api/reviews"))
        .json(&serde_json::json!({"repo": "fixture", "head_ref": "feature", "base_ref": "main"}))
        .send()
        .await
        .unwrap();
    let id = create.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    let resp = client
        .get(format!("{base}/api/reviews/{id}/pr-status"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
}

fn pr_status_gh_router(pr_number: u32, pr_repo: &str, head_sha: String) -> Router {
    Router::new().route(
        &format!("/repos/{pr_repo}/pulls/{pr_number}"),
        get(move || {
            let head_sha = head_sha.clone();
            async move {
                Json(serde_json::json!({
                    "number": pr_number,
                    "title": "t",
                    "user": {"login": "octocat"},
                    "head": {"ref": "pr-branch", "sha": head_sha},
                    "base": {"ref": "main"},
                    "updated_at": "2024-01-01T00:00:00Z",
                    "draft": false,
                    "state": "open",
                    "merged": false,
                    "labels": [],
                    "mergeable_state": "clean"
                }))
            }
        }),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pr_status_reports_local_match_and_live_success_with_zero_commits_behind() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, pr_sha) = fixture_pr_repo(60);
    let gh_router = pr_status_gh_router(60, "acme/widget", pr_sha.clone());
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 60 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let id = resp.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    let status: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}/pr-status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["pr_number"], 60);
    assert_eq!(status["review_snapshot_head_sha"], pr_sha);
    assert_eq!(status["latest_local_ps_tip_sha"], pr_sha);
    assert_eq!(status["local_matches_pr"], true);
    assert_eq!(status["stale"], false);
    assert!(status["unavailable_reason"].is_null());
    assert_eq!(status["pr_head_sha"], pr_sha);
    assert_eq!(status["commits_behind"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pr_status_reports_local_mismatch_after_a_further_local_commit_without_a_pr_refresh() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, pr_sha) = fixture_pr_repo(61);
    let gh_router = pr_status_gh_router(61, "acme/widget", pr_sha.clone());
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 61 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let id = resp.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    // Move `refs/kbc/pr/61` forward locally (simulating a later `pr fetch`
    // that landed new commits) WITHOUT re-binding — `pr_head_sha` on the
    // review row stays at the ORIGINAL snapshot.
    git(&dir, &["checkout", "-q", "--detach", "refs/kbc/pr/61"]);
    std::fs::write(dir.join("more.txt"), "more\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "more work"]);
    let new_sha = git_out(&dir, &["rev-parse", "HEAD"]);
    git(&dir, &["update-ref", "refs/kbc/pr/61", &new_sha]);
    git(&dir, &["checkout", "-q", "main"]);

    let snap = client
        .post(format!("{base}/api/reviews/{id}/snapshot"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(snap.status(), 200, "{}", snap.text().await.unwrap());

    let status: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}/pr-status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["review_snapshot_head_sha"], pr_sha);
    assert_eq!(status["latest_local_ps_tip_sha"], new_sha);
    assert_eq!(status["local_matches_pr"], false);
    assert_eq!(status["stale"], true);
    // The live half still degrades honestly even though the mock reports
    // the ORIGINAL sha (never the moved one) — commits_behind is 0 because
    // the live head hasn't moved relative to itself, only local advanced
    // past it.
    assert!(status["unavailable_reason"].is_null());
    assert_eq!(status["pr_head_sha"], pr_sha);
    assert_eq!(
        status["commits_behind"], 0,
        "the live head (pr_sha) is an ancestor of the local tip, so 0 commits sit \
         between the local tip and the (unmoved) live head"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pr_status_degrades_the_live_half_when_github_is_unavailable() {
    let _guard = SERIAL.lock().await;
    let (_repo_tmp, _bare_tmp, dir, pr_sha) = fixture_pr_repo(62);
    // A GitHub mock that 403s the pull-detail call with the exhausted-quota header — RateLimited.
    let gh_router = Router::new().route(
        "/repos/acme/widget/pulls/62",
        get(|| async {
            // V76-R1c — `rate-limited` is minted ONLY from a 403 that carries
            // `X-RateLimit-Remaining: 0`; a bare 403 is `forbidden`.
            (
                axum::http::StatusCode::FORBIDDEN,
                [("x-ratelimit-remaining", "0")],
            )
        }),
    );
    let (gh_addr, _gh_server) = mock_github_server(gh_router).await;

    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.clone(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    let (_tmp, base) = boot(cfg).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 62 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let id = resp.json::<serde_json::Value>().await.unwrap()["id"]
        .as_i64()
        .unwrap();

    let status: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}/pr-status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // LOCAL half still answers, even though the live GitHub call fails.
    assert_eq!(status["review_snapshot_head_sha"], pr_sha);
    assert_eq!(status["latest_local_ps_tip_sha"], pr_sha);
    assert_eq!(status["local_matches_pr"], true);
    assert_eq!(status["stale"], false);
    // LIVE half degrades honestly.
    assert!(status["pr_head_sha"].is_null());
    assert!(status["commits_behind"].is_null());
    assert!(status["unavailable_reason"]
        .as_str()
        .unwrap()
        .contains("rate-limited"));
}

// --- V76-R1a: the start-pr base ladder + async jobs --------------------------
//
// Fixture variant of `fixture_pr_repo` where the bare origin ALSO has a
// `main` branch that advances `extra_main_commits` past the local one (a
// second clone pushes empty commits) — the shape the merge-base default
// and the stale-mirror refusal are about. Returns the three tempdirs
// (all must outlive the test), the repo dir, the base sha, the PR head
// sha and the advanced remote tip.
fn fixture_pr_repo_remote_main(
    pr_number: u32,
    extra_main_commits: u32,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    tempfile::TempDir,
    std::path::PathBuf,
    String,
    String,
    String,
) {
    let bare_tmp = tempfile::tempdir().unwrap();
    let bare_dir = std::fs::canonicalize(bare_tmp.path())
        .unwrap()
        .join("origin.git");
    std::fs::create_dir_all(&bare_dir).unwrap();
    git(&bare_dir, &["init", "-q", "--bare", "-b", "main"]);

    let repo_tmp = tempfile::tempdir().unwrap();
    let repo_dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&repo_dir);
    std::fs::write(repo_dir.join("base.txt"), "base\n").unwrap();
    git(&repo_dir, &["add", "-A"]);
    git(&repo_dir, &["commit", "-q", "-m", "base"]);
    let base_sha = git_out(&repo_dir, &["rev-parse", "HEAD"]);
    git(
        &repo_dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widget.git",
        ],
    );
    git(
        &repo_dir,
        &[
            "config",
            &format!("url.{}.insteadOf", bare_dir.to_str().unwrap()),
            "https://github.com/acme/widget.git",
        ],
    );
    git(&repo_dir, &["push", "-q", "origin", "HEAD:refs/heads/main"]);

    // A second clone advances origin's main past the local one — the
    // "the mirror has not fetched for months" shape, scaled down.
    let clone_tmp = tempfile::tempdir().unwrap();
    let clone_dir = std::fs::canonicalize(clone_tmp.path())
        .unwrap()
        .join("clone");
    git(
        &repo_dir,
        &[
            "clone",
            "-q",
            bare_dir.to_str().unwrap(),
            clone_dir.to_str().unwrap(),
        ],
    );
    git(&clone_dir, &["config", "user.email", "test@example.com"]);
    git(&clone_dir, &["config", "user.name", "Test"]);
    for i in 0..extra_main_commits {
        git(
            &clone_dir,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                &format!("remote {i}"),
            ],
        );
    }
    git(
        &clone_dir,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    let remote_tip = git_out(&clone_dir, &["rev-parse", "HEAD"]);

    git(&repo_dir, &["checkout", "-q", "-b", "pr-branch"]);
    std::fs::write(repo_dir.join("feature.txt"), "feature\n").unwrap();
    git(&repo_dir, &["add", "-A"]);
    git(&repo_dir, &["commit", "-q", "-m", "pr commit"]);
    let pr_sha = git_out(&repo_dir, &["rev-parse", "HEAD"]);
    git(
        &repo_dir,
        &[
            "push",
            "-q",
            "origin",
            &format!("HEAD:refs/pull/{pr_number}/head"),
        ],
    );
    git(&repo_dir, &["checkout", "-q", "main"]);

    (
        repo_tmp, bare_tmp, clone_tmp, repo_dir, base_sha, pr_sha, remote_tip,
    )
}

/// The GitHub mock `start-pr`'s metadata enrichment expects, with an
/// optional artificial delay on the `pulls/{n}` route (the attach test
/// needs the job to still be running when the second POST lands).
fn gh_pull_router(pr_number: u32, pr_sha: &str, delay: std::time::Duration) -> Router {
    let pulls_path = format!("/repos/acme/widget/pulls/{pr_number}");
    let checks_path = format!("/repos/acme/widget/commits/{pr_sha}/check-runs");
    let pr_sha_owned = pr_sha.to_string();
    let router = Router::new()
        .route(
            &pulls_path,
            get(move || {
                let pr_sha = pr_sha_owned.clone();
                async move {
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    Json(serde_json::json!({
                        "number": 42,
                        "title": "Add feature",
                        "user": {"login": "octocat"},
                        "head": {"ref": "pr-branch", "sha": pr_sha},
                        "base": {"ref": "main"},
                        "updated_at": "2024-01-01T00:00:00Z",
                        "draft": false,
                        "state": "open",
                        "merged": false,
                        "labels": [],
                        "mergeable_state": "clean"
                    }))
                }
            }),
        )
        .route(
            &checks_path,
            get(|| async { Json(serde_json::json!({ "check_runs": [] })) }),
        );
    router
}

/// `gh_pull_router` with an explicit PR target branch — the mock's `base.ref`
/// is what the daemon's README §6 forge rung reads, so a PR targeting
/// `develop` needs a mock that SAYS `develop`.
fn gh_pull_router_targeting(pr_number: u32, pr_sha: &str, base_ref: &str) -> Router {
    let pulls_path = format!("/repos/acme/widget/pulls/{pr_number}");
    let checks_path = format!("/repos/acme/widget/commits/{pr_sha}/check-runs");
    let pr_sha_owned = pr_sha.to_string();
    let base_ref = base_ref.to_string();
    Router::new()
        .route(
            &pulls_path,
            get(move || {
                let pr_sha = pr_sha_owned.clone();
                let base_ref = base_ref.clone();
                async move {
                    Json(serde_json::json!({
                        "number": 42,
                        "title": "Add feature",
                        "user": {"login": "octocat"},
                        "head": {"ref": "pr-branch", "sha": pr_sha},
                        "base": {"ref": base_ref},
                        "updated_at": "2024-01-01T00:00:00Z",
                        "draft": false,
                        "state": "open",
                        "merged": false,
                        "labels": [],
                        "mergeable_state": "clean"
                    }))
                }
            }),
        )
        .route(
            &checks_path,
            get(|| async { Json(serde_json::json!({ "check_runs": [] })) }),
        )
}

/// The `start-pr` fixture where the PR targets a NON-DEFAULT branch:
/// `develop` forks at the base commit and takes its own commit BEFORE the
/// PR branches off it, so the PR's true fork point is unreachable from
/// `main` — a base resolved against the default branch is a DIFFERENT sha,
/// not a mislabelled one. Both branches advance on origin afterwards, so
/// the base rung's fetch is load-bearing. Returns the three tempdirs (all
/// must outlive the test), the repo dir, the commit both branches forked
/// from, the PR's true fork point on `develop`, the PR head sha, and
/// `origin/main`'s advanced tip.
#[allow(clippy::type_complexity)]
fn fixture_pr_repo_remote_develop(
    pr_number: u32,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    tempfile::TempDir,
    std::path::PathBuf,
    String,
    String,
    String,
    String,
) {
    let bare_tmp = tempfile::tempdir().unwrap();
    let bare_dir = bare_tmp.path().join("origin.git");
    std::fs::create_dir_all(&bare_dir).unwrap();
    git(&bare_dir, &["init", "-q", "--bare", "-b", "main"]);

    let repo_tmp = tempfile::tempdir().unwrap();
    let repo_dir = repo_tmp.path().to_path_buf();
    git(&repo_dir, &["init", "-q", "-b", "main"]);
    git(&repo_dir, &["config", "user.email", "test@example.com"]);
    git(&repo_dir, &["config", "user.name", "Test"]);
    std::fs::write(repo_dir.join("base.txt"), "base\n").unwrap();
    git(&repo_dir, &["add", "-A"]);
    git(&repo_dir, &["commit", "-q", "-m", "base"]);
    let fork_sha = git_out(&repo_dir, &["rev-parse", "HEAD"]);
    git(
        &repo_dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widget.git",
        ],
    );
    git(
        &repo_dir,
        &[
            "config",
            &format!("url.{}.insteadOf", bare_dir.display()),
            "https://github.com/acme/widget.git",
        ],
    );
    git(&repo_dir, &["push", "-q", "origin", "HEAD:refs/heads/main"]);

    // `develop` forks at the base commit and adds its own commit, so the
    // PR's fork point is NOT on `main`.
    git(&repo_dir, &["checkout", "-q", "-b", "develop"]);
    std::fs::write(repo_dir.join("dev.txt"), "dev\n").unwrap();
    git(&repo_dir, &["add", "-A"]);
    git(&repo_dir, &["commit", "-q", "-m", "develop commit"]);
    let develop_fork_sha = git_out(&repo_dir, &["rev-parse", "HEAD"]);
    git(
        &repo_dir,
        &["push", "-q", "origin", "HEAD:refs/heads/develop"],
    );

    // The PR branches off `develop`'s tip.
    git(&repo_dir, &["checkout", "-q", "-b", "pr-branch"]);
    std::fs::write(repo_dir.join("feature.txt"), "feature\n").unwrap();
    git(&repo_dir, &["add", "-A"]);
    git(&repo_dir, &["commit", "-q", "-m", "pr commit"]);
    let pr_sha = git_out(&repo_dir, &["rev-parse", "HEAD"]);
    git(
        &repo_dir,
        &[
            "push",
            "-q",
            "origin",
            &format!("HEAD:refs/pull/{pr_number}/head"),
        ],
    );
    git(&repo_dir, &["checkout", "-q", "main"]);

    // A second clone advances `main` on origin, so the mirror is stale and
    // the fetch is the only fresh answer.
    let clone_tmp = tempfile::tempdir().unwrap();
    let clone_dir = std::fs::canonicalize(clone_tmp.path())
        .unwrap()
        .join("clone");
    git(
        &repo_dir,
        &[
            "clone",
            "-q",
            bare_dir.to_str().unwrap(),
            clone_dir.to_str().unwrap(),
        ],
    );
    git(&clone_dir, &["config", "user.email", "test@example.com"]);
    git(&clone_dir, &["config", "user.name", "Test"]);
    git(
        &clone_dir,
        &["commit", "-q", "--allow-empty", "-m", "main moves"],
    );
    let main_tip = git_out(&clone_dir, &["rev-parse", "HEAD"]);
    git(
        &clone_dir,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );

    (
        repo_tmp,
        bare_tmp,
        clone_tmp,
        repo_dir,
        fork_sha,
        develop_fork_sha,
        pr_sha,
        main_tip,
    )
}

async fn boot_pr_fixture(dir: &Path, gh_addr: SocketAddr) -> (tempfile::TempDir, String) {
    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: "fixture".to_string(),
            path: dir.to_path_buf(),
            projects: Vec::new(),
        }],
        kb_daemon: disabled_kb_daemon(),
        github: GithubSection {
            token_file: None,
            api_base: format!("http://{gh_addr}"),
        },
        ..KbCodeConfig::default()
    };
    boot(cfg).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_pr_merge_base_default_is_chosen_and_base_source_is_recorded() {
    let _guard = SERIAL.lock().await;
    let (_r, _b, _c, dir, base_sha, pr_sha, _tip) = fixture_pr_repo_remote_main(42, 2);

    let gh_router = gh_pull_router(42, &pr_sha, std::time::Duration::ZERO);
    let (gh_addr, _gh) = mock_github_server(gh_router).await;
    let (_tmp, base) = boot_pr_fixture(&dir, gh_addr).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 42 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let body: serde_json::Value = resp.json().await.unwrap();

    // The merge-base rung: base_ref is the remote-tracking ref, ps1's
    // base_sha is the merge-base against the FRESH remote tip (the base
    // commit here — the fixture's fork point), and the ladder answer is
    // named on the envelope.
    assert_eq!(body["base_source"], "merge-base");
    assert_eq!(body["base_ref"], "refs/remotes/origin/main");
    assert_eq!(body["base_sha"], base_sha);
    // …and the source is recorded on the stored pr_meta snapshot too.
    assert_eq!(body["pr_meta"]["base_source"], "merge-base");
    let id = body["id"].as_i64().unwrap();

    // The remote-tracking ref was really refreshed to the advanced tip.
    let local_tip = git_out(&dir, &["rev-parse", "refs/remotes/origin/main"]);
    assert_ne!(local_tip, base_sha, "the fetch must move origin/main");

    // GET /api/reviews/{id} reads the same recorded source back.
    let show: serde_json::Value = client
        .get(format!("{base}/api/reviews/{id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(show["pr_meta"]["base_source"], "merge-base");
}

/// RS-U6 — the stale-mirror 409 is gone: ps1's base already comes from the
/// freshly fetched `origin/<default>`, so a stale LOCAL default branch is a
/// `stale-mirror` warning on a 201, never a refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_pr_stale_mirror_is_a_warning_not_a_refusal() {
    let _guard = SERIAL.lock().await;
    let extra = kb_code_server::reviews::STALE_MIRROR_BEHIND_LIMIT + 10;
    let (_r, _b, _c, dir, base_sha, pr_sha, _tip) = fixture_pr_repo_remote_main(43, extra as u32);

    let gh_router = gh_pull_router(43, &pr_sha, std::time::Duration::ZERO);
    let (gh_addr, _gh) = mock_github_server(gh_router).await;
    let (_tmp, base) = boot_pr_fixture(&dir, gh_addr).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 43 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["base_ref"], "refs/remotes/origin/main", "{body}");
    assert_eq!(body["base_source"], "merge-base");
    assert_eq!(body["base_sha"], base_sha.as_str(), "{body}");
    let warnings = body["warnings"].as_array().expect("warnings[]");
    let w = warnings
        .iter()
        .find(|w| w["code"] == "stale-mirror")
        .unwrap_or_else(|| panic!("no stale-mirror warning: {body}"));
    let msg = w["message"].as_str().unwrap();
    assert!(msg.contains(&format!("{extra} commits behind")), "{msg}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_pr_explicit_base_bypasses_the_stale_mirror_refusal() {
    let _guard = SERIAL.lock().await;
    let extra = kb_code_server::reviews::STALE_MIRROR_BEHIND_LIMIT + 10;
    let (_r, _b, _c, dir, _base_sha, pr_sha, _tip) = fixture_pr_repo_remote_main(44, extra as u32);

    let gh_router = gh_pull_router(44, &pr_sha, std::time::Duration::ZERO);
    let (gh_addr, _gh) = mock_github_server(gh_router).await;
    let (_tmp, base) = boot_pr_fixture(&dir, gh_addr).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({
            "repo": "fixture", "pr_number": 44, "base_ref": "main"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        201,
        "an explicit --base bypasses the refusal: {}",
        resp.text().await.unwrap()
    );
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["base_source"], "explicit");
    assert_eq!(body["base_ref"], "main");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_pr_without_the_default_branch_on_the_remote_uses_local_default() {
    let _guard = SERIAL.lock().await;
    // The pre-V76 fixture shape: origin exists (the PR fetch needs it)
    // but has no `main` branch, so the default-branch fetch fails and the
    // ladder falls to the local default — labelled, never silent.
    let (_repo_tmp, _bare_tmp, dir, pr_sha) = fixture_pr_repo(45);

    let gh_router = gh_pull_router(45, &pr_sha, std::time::Duration::ZERO);
    let (gh_addr, _gh) = mock_github_server(gh_router).await;
    let (_tmp, base) = boot_pr_fixture(&dir, gh_addr).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 45 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["base_source"], "local-default");
    assert_eq!(body["base_ref"], "main");
    // The envelope is otherwise the pre-V76 one, additively widened.
    assert_eq!(body["latest_ps"], 1);
    assert_eq!(body["pr_head_sha"], pr_sha);
}

/// Poll the job route until the job settles; fail after ~20 s.
async fn poll_job(base: &str, client: &reqwest::Client, job_id: &str) -> serde_json::Value {
    for _ in 0..200 {
        let body: serde_json::Value = client
            .get(format!("{base}/api/reviews/jobs/{job_id}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if body["status"] != "running" {
            return body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("job {job_id} did not settle within 20 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_pr_async_job_runs_to_done_and_a_second_post_attaches() {
    let _guard = SERIAL.lock().await;
    let (_r, _b, _c, dir, base_sha, pr_sha, _tip) = fixture_pr_repo_remote_main(46, 2);

    // The metadata call stalls for 2 s, so the job is provably still
    // running when the second POST lands.
    let gh_router = gh_pull_router(46, &pr_sha, std::time::Duration::from_secs(2));
    let (gh_addr, _gh) = mock_github_server(gh_router).await;
    let (_tmp, base) = boot_pr_fixture(&dir, gh_addr).await;
    let client = reqwest::Client::new();

    let first = client
        .post(format!("{base}/api/reviews/pr?async=1"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 46 }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 202, "{}", first.text().await.unwrap());
    let first_body: serde_json::Value = first.json().await.unwrap();
    assert_eq!(first_body["status"], "running");
    let job_id = first_body["job_id"].as_str().unwrap().to_string();
    assert!(job_id.starts_with("job_"), "{job_id}");

    // The running job is observable on the bearer read route.
    let running: serde_json::Value = client
        .get(format!("{base}/api/reviews/jobs/{job_id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(running["status"], "running");
    assert_eq!(running["repo"], "fixture");
    assert_eq!(running["pr_number"], 46);
    assert!(running["progress"]["stage"].as_str().is_some(), "{running}");

    // A second POST for the same (repo, PR) ATTACHES — same job id, no
    // second fetch.
    let second = client
        .post(format!("{base}/api/reviews/pr?async=1"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 46 }))
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), 202, "{}", second.text().await.unwrap());
    let second_body: serde_json::Value = second.json().await.unwrap();
    assert_eq!(second_body["job_id"], job_id);
    assert_eq!(second_body["attached"], true);

    // The job settles done with the full creation envelope — the SAME
    // shape the synchronous route returns, base_source included.
    let settled = poll_job(&base, &client, &job_id).await;
    assert_eq!(settled["status"], "done", "{settled}");
    let review_id = settled["review_id"].as_i64().unwrap();
    let result = &settled["result"];
    assert_eq!(result["id"], review_id);
    assert_eq!(result["base_source"], "merge-base");
    assert_eq!(result["base_sha"], base_sha);
    assert_eq!(result["latest_ps"], 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_pr_async_job_fails_with_the_error_and_404s_for_an_unknown_id() {
    let _guard = SERIAL.lock().await;
    // No refs/pull/999/head on origin — the load-bearing fetch fails
    // inside the job.
    let (_repo_tmp, _bare_tmp, dir, _pr_sha) = fixture_pr_repo(47);
    let (_tmp, base) = boot_with_repo("fixture", &dir).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr?async=1"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 999 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 202, "{}", resp.text().await.unwrap());
    let job_id = resp.json::<serde_json::Value>().await.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();

    let settled = poll_job(&base, &client, &job_id).await;
    assert_eq!(settled["status"], "failed", "{settled}");
    assert!(
        settled["error"]
            .as_str()
            .unwrap()
            .contains("PR fetch failed"),
        "{settled}"
    );
    assert!(settled["review_id"].is_null());

    // An unknown id is an honest 404.
    let missing = client
        .get(format!("{base}/api/reviews/jobs/job_000000000000"))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
}

/// RS-U6 — the async job path agrees with the sync route: no stale-mirror
/// refusal any more, the job completes and carries the warning.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_pr_async_job_reports_the_stale_mirror_as_a_warning() {
    let _guard = SERIAL.lock().await;
    let extra = kb_code_server::reviews::STALE_MIRROR_BEHIND_LIMIT + 10;
    let (_r, _b, _c, dir, _base_sha, pr_sha, _tip) = fixture_pr_repo_remote_main(48, extra as u32);

    let gh_router = gh_pull_router(48, &pr_sha, std::time::Duration::ZERO);
    let (gh_addr, _gh) = mock_github_server(gh_router).await;
    let (_tmp, base) = boot_pr_fixture(&dir, gh_addr).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr?async=1"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 48 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 202, "{}", resp.text().await.unwrap());
    let job_id = resp.json::<serde_json::Value>().await.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();

    let settled = poll_job(&base, &client, &job_id).await;
    assert_eq!(settled["status"], "done", "{settled}");
    let warnings = settled["result"]["warnings"]
        .as_array()
        .expect("warnings[]");
    assert!(
        warnings.iter().any(|w| w["code"] == "stale-mirror"),
        "{settled}"
    );
}

/// THE DEFECT, end to end. A PR targeting `develop`, on a repo whose
/// review store is not ready (the whole `start_pr_base` fallback this file
/// exercises), sent with a bare `{repo, pr_number}` body — exactly what the
/// SPA sends. The daemon must resolve `develop` from the forge and capture
/// ps1 against it, so the base is the PR's true fork point and NOT the
/// default branch's. Before the fix the base was `origin/main` and
/// `base_sha` was a different commit; nothing on the envelope said so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_pr_bases_a_develop_targeting_pr_on_develop_on_a_store_less_repo() {
    let _guard = SERIAL.lock().await;
    let (_r, _b, _c, dir, fork_sha, develop_fork_sha, pr_sha, _main_tip) =
        fixture_pr_repo_remote_develop(50);
    assert_ne!(fork_sha, develop_fork_sha, "the fixture must separate them");

    let gh_router = gh_pull_router_targeting(50, &pr_sha, "develop");
    let (gh_addr, _gh) = mock_github_server(gh_router).await;
    let (_tmp, base) = boot_pr_fixture(&dir, gh_addr).await;
    let client = reqwest::Client::new();

    // The bare body the SPA sends — no `base_ref` at all.
    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 50 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let body: serde_json::Value = resp.json().await.unwrap();

    // The PR's TARGET, fetched fresh and merge-based against.
    assert_eq!(body["base_ref"], "refs/remotes/origin/develop", "{body}");
    assert_eq!(body["base_source"], "merge-base", "{body}");
    assert_eq!(body["base_sha"], develop_fork_sha.as_str(), "{body}");
    // The base block reads back as an AUTO `track` policy on that branch —
    // the property D15's retarget-follow and D18's auto-close gate on. A
    // `user` pin here would silently disable both.
    assert_eq!(body["base"]["mode"], "track", "{body}");
    assert_eq!(body["base"]["branch"], "develop", "{body}");
    assert_eq!(body["base"]["set_by"], "auto", "{body}");
    // The fetch really refreshed the TARGET's remote-tracking ref. The
    // default branch is not consulted at all once the forge names a usable
    // target — the ladder stops at the first candidate that fetches.
    assert_eq!(
        git_out(&dir, &["rev-parse", "refs/remotes/origin/develop"]),
        develop_fork_sha
    );
    // Nothing needed a warning: the forge named a target and it was used.
    let warnings = body["warnings"].as_array().expect("warnings[]");
    assert!(
        !warnings.iter().any(|w| w["code"] == "pr-target-assumed"),
        "{body}"
    );
}

/// The other half of the contract: when the forge CANNOT name the target,
/// the envelope must SAY the default branch was assumed. A PR whose
/// metadata call 404s is the honest reproduction — the daemon cannot know
/// the target, and must not let the default branch look like a decision.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_pr_says_so_when_the_forge_cannot_name_the_pr_target() {
    let _guard = SERIAL.lock().await;
    let (_r, _b, _c, dir, _base_sha, pr_sha, _main_tip) = fixture_pr_repo_remote_main(51, 2);

    // No `pulls/{n}` route at all: `get_pull` 404s, so the forge names
    // nothing — the honest "target unknown" shape.
    let (gh_addr, _gh) = mock_github_server(Router::new()).await;
    let (_tmp, base) = boot_pr_fixture(&dir, gh_addr).await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/api/reviews/pr"))
        .json(&serde_json::json!({ "repo": "fixture", "pr_number": 51 }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let body: serde_json::Value = resp.json().await.unwrap();

    // The pre-existing degradation: the default branch, fetched fresh.
    assert_eq!(body["base_ref"], "refs/remotes/origin/main", "{body}");
    assert_eq!(body["base_source"], "merge-base", "{body}");
    // …now SAYING so. Without this the operator cannot tell a PR against
    // `main` from one against `develop` whose target never resolved.
    let warnings = body["warnings"].as_array().expect("warnings[]");
    let w = warnings
        .iter()
        .find(|w| w["code"] == "pr-target-assumed")
        .unwrap_or_else(|| panic!("no pr-target-assumed warning: {body}"));
    let msg = w["message"].as_str().unwrap();
    assert!(msg.contains("main"), "{msg}");
    assert!(msg.contains("--base"), "{msg}");
    // …and the PR head still bound: the head FETCH, not the metadata call,
    // is the load-bearing one.
    assert_eq!(body["pr_head_sha"], pr_sha, "{body}");
}
