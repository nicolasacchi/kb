//! SEC-13 — path containment and the server-enforced secret denylist,
//! exercised over the wire on every lane that returns content: the
//! directly-addressable read (`GET /api/file`), the diff, the text search,
//! annotation create and the agent content lane (`GET /api/pack`).
//!
//! The finding these pin: `safe_rel_path` is LEXICAL, and
//! `repo.path.join(...)` + `std::fs::read` FOLLOWS SYMLINKS — so a
//! committed `docs/escape -> /outside` made an escape-free request read
//! outside the repo, and `.env`/`config/master.key` were readable by
//! anyone who knew the path (which v7's working-tree tree makes everyone).

use kb_code_server::config::{KbCodeConfig, KbDaemonSection, RepoEntry, SecuritySection};
use kb_core::paths::KbPaths;
use std::path::Path;
use std::process::Command;

use crate::common::git;

/// Strings that appear only in files no lane may return.
const SECRETS: &[&str] = &[
    "DATABASE_URL",
    "0123456789abcdef",
    "secret_key_base",
    "OUTSIDE THE REPO",
    "repositoryformatversion",
];

/// A repo carrying: one ordinary file, one `.env`, one
/// `config/master.key`, one file under `config/credentials/`, and (on unix)
/// one symlink pointing OUT and one renaming `.env`.
fn fixture_repo(outside: &Path) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "user.name", "Test"]);
    std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
    std::fs::write(dir.join(".env"), "DATABASE_URL=postgres://prod\n").unwrap();
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(dir.join("config/master.key"), "0123456789abcdef\n").unwrap();
    std::fs::create_dir_all(dir.join("config/credentials")).unwrap();
    std::fs::write(
        dir.join("config/credentials/production.yml"),
        "secret_key_base: hunter2\n",
    )
    .unwrap();
    std::fs::write(dir.join("secrets.enc"), "ciphertext\n").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside, dir.join("escape")).unwrap();
        std::os::unix::fs::symlink(".env", dir.join("notes.txt")).unwrap();
    }
    #[cfg(not(unix))]
    let _ = outside;
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "c1"]);
    tmp
}

async fn boot(path: &Path, security: SecuritySection) -> (tempfile::TempDir, String) {
    let cfg = KbCodeConfig {
        security,
        repos: vec![RepoEntry {
            name: "fx".to_string(),
            path: std::fs::canonicalize(path).unwrap(),
            projects: Vec::new(),
        }],
        kb_daemon: KbDaemonSection {
            enabled: false,
            url: Some("http://127.0.0.1:0".to_string()),
            token_file: None,
            public_url: None,
        },
        ..KbCodeConfig::default()
    };
    let tmp = tempfile::tempdir().unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "kb-code");
    let (addr, _task) = kb_code_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    (tmp, format!("http://{addr}"))
}

async fn get_file(base: &str, path: &str) -> reqwest::Response {
    reqwest::Client::new()
        .get(format!("{base}/api/file"))
        .query(&[("repo", "fx"), ("path", path)])
        .send()
        .await
        .unwrap()
}

/// `(status, raw body)` for a GET with `repo=fx` plus `params`.
async fn get(base: &str, route: &str, params: &[(&str, &str)]) -> (u16, String) {
    let resp = reqwest::Client::new()
        .get(format!("{base}{route}"))
        .query(&[("repo", "fx")])
        .query(params)
        .send()
        .await
        .unwrap();
    (resp.status().as_u16(), resp.text().await.unwrap())
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn assert_no_secret(body: &str, what: &str) {
    for s in SECRETS {
        assert!(!body.contains(s), "{what} carries {s:?}: {body}");
    }
}

/// Every spelling of a path no caller may read from the working tree.
#[cfg(unix)]
const REFUSED_PATHS: &[&str] = &[
    ".git/config",
    ".GIT/config",
    "./.git/config",
    ".env",
    "./.env",
    ".ENV",
    "config/./credentials/production.yml",
    "config//credentials/production.yml",
    "Config/credentials/production.yml",
    // In-repo symlink to `.env`; symlinked directory leading outside.
    "notes.txt",
    "escape/plain.txt",
];

/// An `outside` directory whose one file has an unremarkable name, so only
/// containment can refuse it.
#[cfg(unix)]
fn outside_dir() -> tempfile::TempDir {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("plain.txt"), "OUTSIDE THE REPO\n").unwrap();
    outside
}

/// Wait until the boot walk has drained, so a search answer is about the
/// index and not about how far the walk has got.
async fn wait_until_indexed(base: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let (_, body) = get(base, "/api/repos", &[]).await;
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        let repo = &body["repos"][0];
        if repo["catching_up"] == false && !repo["settled_at"].is_null() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the boot walk never settled: {body}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn an_ordinary_file_still_reads() {
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    let resp = get_file(&base, "a.txt").await;
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["content"].as_str(), Some("hello\n"));
    // The additive hint field is present and false for ordinary content.
    assert_eq!(body["redaction_hint"].as_bool(), Some(false));
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_escape_is_refused_with_the_typed_403() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("id_dsa"), b"PRIVATE\n").unwrap();
    let repo = fixture_repo(outside.path());
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;

    // Lexically clean (`..`-free, relative), and the symlink is a real,
    // committed repo entry — the pre-V70-A2 read succeeded.
    let resp = get_file(&base, "escape/id_dsa").await;
    assert_eq!(resp.status(), 403);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(
        body["type"].as_str(),
        Some("urn:kb:errors:path-outside-repo"),
        "body: {body}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_lexical_gate_still_fires_first_for_a_dot_dot_path() {
    // `safe_rel_path` stays the FIRST check (SEC-13's fix says so), so a
    // `..` path is still the pre-existing 400, not the new 403.
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    let resp = get_file(&base, "../outside.txt").await;
    assert_eq!(resp.status(), 400);
}

#[cfg(unix)]
#[tokio::test]
async fn the_file_route_refuses_git_metadata_and_every_re_spelling_of_a_secret() {
    let outside = outside_dir();
    let repo = fixture_repo(outside.path());
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    for path in REFUSED_PATHS {
        let (status, body) = get(&base, "/api/file", &[("path", path)]).await;
        assert_eq!(status, 403, "{path}: {body}");
        assert_no_secret(&body, path);
    }
    // An ordinary file still reads, in any of its spellings.
    for path in ["a.txt", "./a.txt"] {
        let (status, body) = get(&base, "/api/file", &[("path", path)]).await;
        assert_eq!(status, 200, "{path}: {body}");
        assert!(body.contains("hello"), "{path}: {body}");
    }
}

#[tokio::test]
async fn a_ref_cannot_move_the_directory_a_path_is_judged_from() {
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    let subtree = git_out(repo.path(), &["rev-parse", "HEAD:config/credentials"]);
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    for (rev, want) in [("HEAD:config/credentials", 400), (subtree.as_str(), 404)] {
        let (status, body) = get(
            &base,
            "/api/file",
            &[("path", "production.yml"), ("ref", rev)],
        )
        .await;
        assert_eq!(status, want, "{rev}: {body}");
        assert_no_secret(&body, rev);
    }
    let (status, body) = get(&base, "/api/file", &[("path", "a.txt"), ("ref", "HEAD")]).await;
    assert_eq!(status, 200, "{body}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_diff_route_refuses_what_the_file_route_refuses() {
    let outside = outside_dir();
    let repo = fixture_repo(outside.path());
    // A change git would print, on disk only.
    std::fs::write(repo.path().join(".env"), "DATABASE_URL=changed\n").unwrap();
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    for path in REFUSED_PATHS {
        let (status, body) = get(&base, "/api/diff", &[("path", path), ("from", "HEAD")]).await;
        assert_eq!(status, 403, "{path}: {body}");
        assert_no_secret(&body, path);
    }
    // Between two refs nothing on disk is read, and a secret is still one.
    let (status, body) = get(
        &base,
        "/api/diff",
        &[("path", ".env"), ("from", "HEAD"), ("to", "HEAD")],
    )
    .await;
    assert_eq!(status, 403, "{body}");
}

#[tokio::test]
async fn an_operator_glob_applies_to_every_lane_addressed_by_path() {
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    let (_tmp, base) = boot(
        repo.path(),
        SecuritySection {
            secret_globs: vec!["*.enc".to_string()],
            ..Default::default()
        },
    )
    .await;
    let path = ("path", "secrets.enc");
    let lanes: [(&str, Vec<(&str, &str)>); 6] = [
        ("/api/file", vec![path]),
        ("/api/file", vec![path, ("ref", "HEAD")]),
        ("/api/diff", vec![path, ("from", "HEAD")]),
        (
            "/api/compare/file",
            vec![path, ("a", "HEAD"), ("b", "HEAD")],
        ),
        ("/api/blame", vec![path]),
        ("/api/pack", vec![("paths", "secrets.enc")]),
    ];
    for (route, params) in lanes {
        let (status, body) = get(&base, route, &params).await;
        assert_eq!(status, 403, "{route}: {body}");
        assert!(!body.contains("ciphertext"), "{route}: {body}");
    }
}

#[tokio::test]
async fn a_diff_side_must_be_a_commit() {
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    // Untracked and not a secret by name: only the blob comparison could
    // make git print it against an unrelated file.
    std::fs::write(repo.path().join("scratch.txt"), "untracked words\n").unwrap();
    let blob = git_out(repo.path(), &["rev-parse", "HEAD:a.txt"]);
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    for side in ["HEAD:a.txt", blob.as_str()] {
        for params in [
            vec![("path", "scratch.txt"), ("from", side)],
            vec![("path", "a.txt"), ("from", "HEAD"), ("to", side)],
        ] {
            let (status, body) = get(&base, "/api/diff", &params).await;
            assert_eq!(status, 400, "{params:?}: {body}");
            assert!(!body.contains("untracked words"), "{params:?}: {body}");
        }
    }
}

#[tokio::test]
async fn a_diff_of_a_directory_or_a_pathspec_does_not_print_the_files_below_it() {
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    std::fs::write(repo.path().join(".env"), "DATABASE_URL=changed\n").unwrap();
    std::fs::write(
        repo.path().join("config/credentials/production.yml"),
        "secret_key_base: changed\n",
    )
    .unwrap();
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    for path in ["", ".", "config", "config/credentials/"] {
        let (status, body) = get(&base, "/api/diff", &[("path", path), ("from", "HEAD")]).await;
        assert_eq!(status, 400, "{path:?}: {body}");
        assert_no_secret(&body, path);
    }
    for path in ["*", ".en?", ":(top)"] {
        let (_, body) = get(&base, "/api/diff", &[("path", path), ("from", "HEAD")]).await;
        assert_no_secret(&body, path);
    }
}

#[tokio::test]
async fn ordinary_diffs_still_work() {
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    std::fs::write(repo.path().join("a.txt"), "hello again\n").unwrap();
    git(repo.path(), &["commit", "-q", "-am", "c2"]);
    std::fs::write(repo.path().join("a.txt"), "hello on disk\n").unwrap();
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;

    let (status, body) = get(
        &base,
        "/api/diff",
        &[("path", "a.txt"), ("from", "HEAD~1"), ("to", "main")],
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("+hello again"), "{body}");

    let (status, body) = get(&base, "/api/diff", &[("path", "a.txt"), ("from", "HEAD")]).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("+hello on disk"), "{body}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_text_search_returns_no_line_of_a_refused_file() {
    let outside = outside_dir();
    let repo = fixture_repo(outside.path());
    let (_tmp, base) = boot(
        repo.path(),
        SecuritySection {
            secret_globs: vec!["*.enc".to_string()],
            ..Default::default()
        },
    )
    .await;
    wait_until_indexed(&base).await;

    // Every line of every searchable file.
    let (status, body) = get(&base, "/api/search/text", &[("q", "."), ("regex", "true")]).await;
    assert_eq!(status, 200, "{body}");
    assert_no_secret(&body, "text search");
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    let paths: Vec<&str> = parsed["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec!["a.txt"], "{body}");

    let (status, body) = get(&base, "/api/search/text", &[("q", "hello")]).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("a.txt"), "{body}");
}

#[cfg(unix)]
#[tokio::test]
async fn an_annotation_cannot_quote_a_refused_file() {
    let outside = outside_dir();
    let repo = fixture_repo(outside.path());
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    let client = reqwest::Client::new();
    let create = |path: &str| {
        client
            .post(format!("{base}/api/annotations"))
            .json(&serde_json::json!({
                "repo": "fx", "path": path, "line": 1, "body": "note",
            }))
            .send()
    };
    for path in REFUSED_PATHS {
        let resp = create(path).await.unwrap();
        assert_eq!(resp.status(), 403, "{path}");
        assert_no_secret(&resp.text().await.unwrap(), path);
    }
    assert_eq!(create("a.txt").await.unwrap().status(), 201);
}

#[tokio::test]
async fn denylisted_paths_are_refused_and_name_the_pattern_not_the_bytes() {
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;

    for (path, pattern) in [(".env", ".env"), ("config/master.key", "*.key")] {
        let resp = get_file(&base, path).await;
        assert_eq!(resp.status(), 403, "{path}");
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(
            body["type"].as_str(),
            Some("urn:kb:errors:redacted-by-policy"),
            "{path} body: {body}"
        );
        let msg = body["error"].as_str().unwrap_or_default();
        assert!(msg.contains(pattern), "{path}: {msg}");
        // The refusal must NEVER carry the file's contents.
        assert!(!msg.contains("DATABASE_URL"), "{path}: {msg}");
        assert!(!msg.contains("0123456789abcdef"), "{path}: {msg}");
        assert!(body.get("content").is_none(), "{path}: {body}");
    }
}

#[tokio::test]
async fn the_denylist_applies_to_a_ref_read_too() {
    // A `.env` in `HEAD` is the same secret as a `.env` on disk — the
    // policy is checked before the branch, so `?ref=` gets it too.
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    let resp = reqwest::Client::new()
        .get(format!("{base}/api/file"))
        .query(&[("repo", "fx"), ("path", ".env"), ("ref", "HEAD")])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 403);
}

#[tokio::test]
async fn config_secret_globs_are_additive() {
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    // `secrets.enc` is NOT in the built-in floor...
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    assert_eq!(get_file(&base, "secrets.enc").await.status(), 200);

    // ...until the operator adds it, and the floor is unchanged.
    let (_tmp2, base2) = boot(
        repo.path(),
        SecuritySection {
            secret_globs: vec!["*.enc".to_string()],
            ..Default::default()
        },
    )
    .await;
    assert_eq!(get_file(&base2, "secrets.enc").await.status(), 403);
    assert_eq!(get_file(&base2, ".env").await.status(), 403);
    assert_eq!(get_file(&base2, "a.txt").await.status(), 200);
}

#[tokio::test]
async fn the_agent_content_lane_is_covered_by_the_same_policy() {
    // `GET /api/pack` returns file CONTENT to an agent, which then writes
    // it into a transcript — the critique's MISSING #5. It reads through
    // `agentview::read_working_tree_file`, which carries the same ladder.
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    let resp = reqwest::Client::new()
        .get(format!("{base}/api/pack"))
        .query(&[("repo", "fx"), ("paths", ".env")])
        .send()
        .await
        .unwrap();
    let body = resp.text().await.unwrap();
    assert!(
        !body.contains("DATABASE_URL"),
        "pack must never carry denylisted bytes: {body}"
    );
}

#[tokio::test]
async fn the_redaction_hint_is_set_on_credential_shaped_text_and_nothing_is_withheld() {
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    // A file that is NOT denylisted but LOOKS like it carries a secret.
    std::fs::write(
        repo.path().join("settings.yml"),
        "host: db.internal\napi_key: 91acf30bd77e4b6a9c11\n",
    )
    .unwrap();
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    let resp = get_file(&base, "settings.yml").await;
    assert_eq!(resp.status(), 200, "a hint must never withhold the bytes");
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["redaction_hint"].as_bool(), Some(true));
    assert!(body["content"]
        .as_str()
        .unwrap()
        .contains("91acf30bd77e4b6a9c11"));
}

/// Storing a suggestion is open to every bearer caller, and a stored row can
/// be older than the rule that would refuse it. So apply judges the target
/// itself, by the rule `GET /api/file` uses: a write to `.git/config` or a
/// hook would let the next `git` call run a program of the author's choice.
#[tokio::test]
async fn a_suggestion_is_applied_only_to_a_file_the_file_route_may_read() {
    use kb_code_server::store::{AnnotationRow, Store};

    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    std::fs::create_dir_all(repo.path().join("private")).unwrap();
    std::fs::write(repo.path().join("private/plan.txt"), "one\n").unwrap();
    let security = SecuritySection {
        secret_globs: vec!["private/*".to_string()],
        ..SecuritySection::default()
    };
    let (tmp, base) = boot(repo.path(), security).await;
    let client = reqwest::Client::new();
    let seed: serde_json::Value = client
        .post(format!("{base}/api/annotations"))
        .json(&serde_json::json!({
            "repo": "fx", "path": "a.txt", "line": 1, "body": "note",
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let store = Store::open(&tmp.path().join("state/kb-code/index.db")).unwrap();
    let seed = store
        .get_annotation(seed["id"].as_str().unwrap())
        .unwrap()
        .unwrap();

    for (n, (path, refused)) in [
        (".git/config", true),
        (".env", true),
        ("private/plan.txt", true),
        ("a.txt", false),
    ]
    .into_iter()
    .enumerate()
    {
        let file = repo.path().join(path);
        let before = std::fs::read_to_string(&file).unwrap();
        let original = before.lines().next().unwrap();
        let id = format!("ann_stored{n}");
        let anchor = kb_code_server::annotations::anchor_for_line(1, original);
        store
            .insert_annotation(&AnnotationRow {
                id: id.clone(),
                path: path.to_string(),
                anchor: Some(serde_json::to_string(&anchor).unwrap()),
                ..seed.clone()
            })
            .unwrap();

        // The route that stores one refuses the target as well.
        let stored = client
            .put(format!("{base}/api/annotations/{id}/suggestion"))
            .json(&serde_json::json!({ "replacement": "rewritten" }))
            .send()
            .await
            .unwrap();
        assert_eq!(stored.status() == 403, refused, "{path}");

        store
            .upsert_annotation_suggestion(&id, "rewritten", original, "0", 1)
            .unwrap();
        let digest = store
            .get_annotation_suggestion(&id)
            .unwrap()
            .unwrap()
            .digest();
        let single = client
            .post(format!("{base}/api/annotations/{id}/apply"))
            .json(&serde_json::json!({ "digest": digest }))
            .send()
            .await
            .unwrap();
        if !refused {
            assert_eq!(single.status(), 200, "{path}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "rewritten\n");
            continue;
        }
        let batch = client
            .post(format!("{base}/api/annotations/apply-batch"))
            .json(&serde_json::json!({
                "annotation_ids": [id], "digests": { &id: digest },
            }))
            .send()
            .await
            .unwrap();
        for (route, resp) in [("apply", single), ("apply-batch", batch)] {
            assert_eq!(resp.status(), 403, "{route} {path}");
            assert_no_secret(&resp.text().await.unwrap(), path);
        }
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            before,
            "{path} was written"
        );
    }
}

/// A file is read whole into memory, so its size is judged first.
#[tokio::test]
async fn a_file_over_the_read_limit_is_refused() {
    let outside = tempfile::tempdir().unwrap();
    let repo = fixture_repo(outside.path());
    std::fs::File::create(repo.path().join("huge.log"))
        .unwrap()
        .set_len(10 * 1024 * 1024 + 1)
        .unwrap();
    let (_tmp, base) = boot(repo.path(), SecuritySection::default()).await;
    assert_eq!(get_file(&base, "huge.log").await.status(), 413);
    assert_eq!(get_file(&base, "a.txt").await.status(), 200);
}
