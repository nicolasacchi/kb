//! W1.6 — end-to-end: `bind_and_spawn` wires the real store + git +
//! live-mirror sink + SSE bus together into a browsable daemon. Real git
//! subprocess fixtures (mirrors `tests/mirror_matrix.rs`'s own convention)
//! plus a real background watcher thread — polling/settling helpers, never
//! a fixed sleep-and-pray for the assertion itself.
//!
//! Serialized (see `tests/mirror_matrix.rs`'s own `SERIAL` rationale): each
//! `#[test]` fn here spins up a REAL daemon with a real background watcher
//! thread and real `git` subprocesses; running several at once starves each
//! other for CPU under a loaded box, which is a test-harness artifact, not a
//! property of the daemon itself.
//!
//! `TMPDIR` discipline: set `TMPDIR` in the environment before running (the
//! workspace CLAUDE.md build tips) — `tempfile::tempdir()` honours it.

use kb_code_server::config::{KbCodeConfig, RepoEntry};
use kb_core::paths::KbPaths;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;

use crate::common::{git, init_repo};
static SERIAL: AsyncMutex<()> = AsyncMutex::const_new(());

/// Poll `f` (an async predicate) until it returns `true` or `timeout`
/// elapses — never a fixed sleep-and-pray for the assertion itself.
async fn wait_until_async<F, Fut>(timeout: Duration, mut f: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + timeout;
    loop {
        if f().await {
            return true;
        }
        if Instant::now() >= deadline {
            return f().await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn boot_with_repo(
    repo_path: &Path,
    repo_name: &str,
) -> (
    tempfile::TempDir,
    String,
    tokio::task::JoinHandle<anyhow::Result<()>>,
) {
    let cfg = KbCodeConfig {
        repos: vec![RepoEntry {
            name: repo_name.to_string(),
            path: std::fs::canonicalize(repo_path).unwrap(),
            projects: Vec::new(),
        }],
        ..KbCodeConfig::default()
    };
    let tmp = tempfile::tempdir().unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "kb-code");
    let (addr, task) = kb_code_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve_on_random_port_with_paths");
    (tmp, format!("http://{addr}"), task)
}

/// Opens `<base>/api/events` and continuously appends raw bytes into a
/// shared buffer — a crude but sufficient substring-search fixture for
/// asserting "an SSE client observed frame X" without re-deriving a full
/// SSE frame parser in a test file (`kb-code-cli`'s `sse` module already
/// owns that for the CLI side).
async fn open_events_buffer(base: &str) -> Arc<AsyncMutex<String>> {
    let buf = Arc::new(AsyncMutex::new(String::new()));
    let buf2 = buf.clone();
    let url = format!("{base}/api/events");
    let resp = reqwest::Client::new()
        .get(&url)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .expect("connect SSE");
    tokio::spawn(async move {
        use futures::StreamExt;
        let mut stream = resp.bytes_stream();
        while let Some(Ok(chunk)) = stream.next().await {
            let mut b = buf2.lock().await;
            b.push_str(&String::from_utf8_lossy(&chunk));
        }
    });
    buf
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn boot_indexes_repo_and_reports_it_via_api_repos() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(
        dir.join("lib.rs"),
        b"fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join("app.py"), b"def hi():\n    pass\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base, _task) = boot_with_repo(&dir, "fixture").await;
    let client = reqwest::Client::new();

    let ok = wait_until_async(Duration::from_secs(15), || {
        let client = client.clone();
        let base = base.clone();
        async move {
            let body: serde_json::Value = client
                .get(format!("{base}/api/repos"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            body["repos"][0]["file_count"].as_u64().unwrap_or(0) >= 2
        }
    })
    .await;
    assert!(ok, "expected the initial boot walk to populate file_count");

    let body: serde_json::Value = client
        .get(format!("{base}/api/repos"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let repo = &body["repos"][0];
    assert_eq!(repo["name"], "fixture");
    assert!(repo["symbol_count"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(repo["head"]["branch"], "main");
    assert!(repo["head"]["sha"].as_str().is_some());
    assert!(
        repo["watcher"] == "watching" || repo["watcher"] == "polling",
        "got: {repo:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_edit_updates_file_content_and_emits_mirror_updated_sse() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(
        dir.join("lib.rs"),
        b"fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
    )
    .unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base, _task) = boot_with_repo(&dir, "fixture").await;
    let client = reqwest::Client::new();

    // Let the initial boot walk settle before opening the SSE tap, so the
    // buffer below only has to observe the NEW edit's event.
    assert!(
        wait_until_async(Duration::from_secs(15), || {
            let client = client.clone();
            let base = base.clone();
            async move {
                let body: serde_json::Value = client
                    .get(format!("{base}/api/repos"))
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                body["repos"][0]["file_count"].as_u64().unwrap_or(0) >= 1
            }
        })
        .await
    );

    let events_buf = open_events_buffer(&base).await;
    // Let the SSE connection establish + drain the startup replay tail
    // (head_moved + full_reconcile from the watcher's own boot reconcile).
    tokio::time::sleep(Duration::from_millis(300)).await;
    events_buf.lock().await.clear();

    std::fs::write(
        dir.join("lib.rs"),
        b"fn add(a: i32, b: i32, c: i32) -> i32 {\n    a + b + c\n}\nfn extra() {}\n",
    )
    .unwrap();

    // `content` updates the instant the fs write completes (`/api/file`'s
    // no-ref path is a direct `fs::read`, independent of the store — see
    // `routes::file`'s doc) — long before the debounced watcher (250ms) has
    // even noticed, let alone before the sink's async worker has derived
    // and persisted symbols/highlights. Wait for ALL THREE together so this
    // poll only succeeds once the sink has actually caught up, not just
    // once the raw bytes moved.
    let ok = wait_until_async(Duration::from_secs(15), || {
        let client = client.clone();
        let base = base.clone();
        async move {
            let body: serde_json::Value = client
                .get(format!("{base}/api/file"))
                .query(&[("repo", "fixture"), ("path", "lib.rs")])
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let content_ok = body["content"]
                .as_str()
                .map(|c| c.contains("extra"))
                .unwrap_or(false);
            let highlights_ok = body["highlights"].as_array().is_some_and(|a| !a.is_empty());
            let symbols_ok = body["symbols"].as_array().is_some_and(|a| a.len() >= 2);
            content_ok && highlights_ok && symbols_ok
        }
    })
    .await;
    assert!(
        ok,
        "expected /api/file to serve the edited content with derived symbols+highlights"
    );

    let body: serde_json::Value = client
        .get(format!("{base}/api/file"))
        .query(&[("repo", "fixture"), ("path", "lib.rs")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["encoding"], "utf8");
    assert_eq!(body["lang"], "rust");
    assert!(
        body["highlights"].as_array().is_some_and(|a| !a.is_empty()),
        "expected non-empty highlight spans: {body:?}"
    );
    assert!(
        body["symbols"].as_array().is_some_and(|a| a.len() >= 2),
        "expected add+extra symbols: {body:?}"
    );

    let sse_ok = wait_until_async(Duration::from_secs(10), || {
        let events_buf = events_buf.clone();
        async move {
            let b = events_buf.lock().await;
            b.contains("mirror.updated") && b.contains("lib.rs")
        }
    })
    .await;
    assert!(
        sse_ok,
        "expected an SSE mirror.updated frame naming lib.rs: {}",
        events_buf.lock().await
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checkout_moves_head_updates_repos_and_emits_head_moved_sse() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("f.txt"), b"base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.join("f.txt"), b"feature\n").unwrap();
    git(&dir, &["commit", "-q", "-am", "feature commit"]);
    git(&dir, &["checkout", "-q", "main"]);

    let (_tmp, base, _task) = boot_with_repo(&dir, "fixture").await;
    let client = reqwest::Client::new();

    assert!(
        wait_until_async(Duration::from_secs(15), || {
            let client = client.clone();
            let base = base.clone();
            async move {
                let body: serde_json::Value = client
                    .get(format!("{base}/api/repos"))
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                body["repos"][0]["head"]["branch"] == "main"
            }
        })
        .await
    );

    let events_buf = open_events_buffer(&base).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    events_buf.lock().await.clear();

    git(&dir, &["checkout", "-q", "feature"]);

    let ok = wait_until_async(Duration::from_secs(20), || {
        let client = client.clone();
        let base = base.clone();
        async move {
            let body: serde_json::Value = client
                .get(format!("{base}/api/repos"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            body["repos"][0]["head"]["branch"] == "feature"
        }
    })
    .await;
    assert!(ok, "expected /api/repos to report the new HEAD branch");

    let sse_ok = wait_until_async(Duration::from_secs(10), || {
        let events_buf = events_buf.clone();
        async move { events_buf.lock().await.contains("repo.head_moved") }
    })
    .await;
    assert!(
        sse_ok,
        "expected an SSE repo.head_moved frame: {}",
        events_buf.lock().await
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tree_at_an_older_ref_differs_from_head() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("a.txt"), b"a\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);
    std::fs::write(dir.join("b.txt"), b"b\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c2 adds b.txt"]);

    let (_tmp, base, _task) = boot_with_repo(&dir, "fixture").await;
    let client = reqwest::Client::new();

    let head: serde_json::Value = client
        .get(format!("{base}/api/tree"))
        .query(&[("repo", "fixture"), ("ref", "HEAD")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let head_names: Vec<String> = head["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect();
    assert!(head_names.contains(&"a.txt".to_string()));
    assert!(head_names.contains(&"b.txt".to_string()));

    let prev: serde_json::Value = client
        .get(format!("{base}/api/tree"))
        .query(&[("repo", "fixture"), ("ref", "HEAD~1")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let prev_names: Vec<String> = prev["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect();
    assert!(prev_names.contains(&"a.txt".to_string()));
    assert!(
        !prev_names.contains(&"b.txt".to_string()),
        "HEAD~1 must not yet have b.txt: {prev_names:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn symbols_query_finds_a_known_function_by_substring() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(
        dir.join("search.rs"),
        b"fn special_search_target() -> i32 {\n    42\n}\n",
    )
    .unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base, _task) = boot_with_repo(&dir, "fixture").await;
    let client = reqwest::Client::new();

    let ok = wait_until_async(Duration::from_secs(15), || {
        let client = client.clone();
        let base = base.clone();
        async move {
            let body: serde_json::Value = client
                .get(format!("{base}/api/symbols"))
                .query(&[("repo", "fixture"), ("q", "special_search")])
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            body["matches"].as_array().is_some_and(|a| !a.is_empty())
        }
    })
    .await;
    assert!(
        ok,
        "expected the initial index walk to make the symbol findable"
    );

    let body: serde_json::Value = client
        .get(format!("{base}/api/symbols"))
        .query(&[("repo", "fixture"), ("q", "special_search")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let matches = body["matches"].as_array().unwrap();
    assert!(matches
        .iter()
        .any(|m| m["name"] == "special_search_target" && m["path"] == "search.rs"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn symbols_top_form_finds_types_the_plain_form_cuts_off() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    // More methods than the plain form answers, in the file that sorts first.
    let methods: String = (0..210)
        .map(|i| format!("    fn m{i}(&self) {{}}\n"))
        .collect();
    std::fs::write(
        dir.join("a_methods.rs"),
        format!("impl Far {{\n{methods}}}\n"),
    )
    .unwrap();
    std::fs::write(dir.join("z_far.rs"), b"struct Far;\nfn free() {}\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base, _task) = boot_with_repo(&dir, "fixture").await;
    let client = reqwest::Client::new();
    let ask = |params: Vec<(&'static str, &'static str)>| {
        let request = client.get(format!("{base}/api/symbols")).query(&params);
        async move {
            let body: serde_json::Value = request.send().await.unwrap().json().await.unwrap();
            body
        }
    };

    let ok = wait_until_async(Duration::from_secs(15), || {
        let methods = ask(vec![("repo", "fixture"), ("q", "m209")]);
        let far = ask(vec![("repo", "fixture"), ("q", "Far")]);
        async move {
            let found = |b: &serde_json::Value| !b["matches"].as_array().unwrap().is_empty();
            found(&methods.await) && found(&far.await)
        }
    })
    .await;
    assert!(ok, "expected the initial index walk to index both files");

    // The plain form is what other callers read: same keys, same first 200.
    let plain = ask(vec![("repo", "fixture"), ("q", "")]).await;
    let mut keys: Vec<&String> = plain.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["matches", "q", "repo"]);
    let matches = plain["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 200);
    assert!(matches.iter().all(|m| m["kind"] == "method"));

    let top = ask(vec![("repo", "fixture"), ("q", ""), ("top", "1")]).await;
    let names: Vec<&str> = top["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Far", "free"]);
    assert_eq!(top["total"], 2);

    let by_path = ask(vec![("repo", "fixture"), ("q", "Z_FAR"), ("top", "1")]).await;
    assert_eq!(by_path["total"], 2);
    let none = ask(vec![("repo", "fixture"), ("q", "a_meth"), ("top", "1")]).await;
    assert_eq!(none["total"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_file_removes_files_row_but_tree_stays_odb_correct() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(dir.join("doomed.txt"), b"bye\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base, _task) = boot_with_repo(&dir, "fixture").await;
    let client = reqwest::Client::new();

    // Wait for the initial walk to index it (so /api/file's no-ref read
    // definitely starts from a state where the file IS visible).
    assert!(
        wait_until_async(Duration::from_secs(15), || {
            let client = client.clone();
            let base = base.clone();
            async move {
                client
                    .get(format!("{base}/api/file"))
                    .query(&[("repo", "fixture"), ("path", "doomed.txt")])
                    .send()
                    .await
                    .unwrap()
                    .status()
                    .is_success()
            }
        })
        .await
    );

    std::fs::remove_file(dir.join("doomed.txt")).unwrap();

    // The `files` row itself is gone — observable over HTTP via
    // `/api/repos`'s `file_count` (a `COUNT(*)` straight off the store,
    // see `routes::repos`), which is what actually proves the sink's
    // `remove_path` → `store::delete_file` path ran, rather than merely
    // that the file is absent from disk (which `/api/file`'s no-ref read
    // would also report on its own, even if the sink never fired at all —
    // see that route's doc: it reads `fs::read` directly, not the store).
    let ok = wait_until_async(Duration::from_secs(15), || {
        let client = client.clone();
        let base = base.clone();
        async move {
            let body: serde_json::Value = client
                .get(format!("{base}/api/repos"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            body["repos"][0]["file_count"].as_u64().unwrap_or(1) == 0
        }
    })
    .await;
    assert!(
        ok,
        "expected the sink's remove_path to delete the files row (file_count -> 0)"
    );

    let ok = wait_until_async(Duration::from_secs(15), || {
        let client = client.clone();
        let base = base.clone();
        async move {
            client
                .get(format!("{base}/api/file"))
                .query(&[("repo", "fixture"), ("path", "doomed.txt")])
                .send()
                .await
                .unwrap()
                .status()
                == reqwest::StatusCode::NOT_FOUND
        }
    })
    .await;
    assert!(
        ok,
        "expected /api/file (no ref) to 404 once the file is gone"
    );

    // The git ODB still has it at HEAD — an uncommitted working-tree delete
    // doesn't change what's committed, so /api/tree correctly still lists
    // it (this is NOT a bug — see the module's own doc on `tree` being a
    // pure ODB read).
    let tree: serde_json::Value = client
        .get(format!("{base}/api/tree"))
        .query(&[("repo", "fixture"), ("ref", "HEAD")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let names: Vec<String> = tree["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect();
    assert!(
        names.contains(&"doomed.txt".to_string()),
        "the committed tree must still list doomed.txt: {names:?}"
    );
}

/// W2.2 — a mixed-language fixture repo (all six v1 languages: Rust,
/// Python, Ruby, TypeScript/JavaScript, Bash, YAML) indexes cleanly end to
/// end through the real boot walk, and `/api/symbols?q=` finds a symbol in
/// each of the two NEW-this-wave query styles: a TypeScript `tags.scm`
/// definition (an `interface`) and a YAML CST-walk key path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ingest_e2e_mixed_language_repo_indexes_all_six_languages() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(
        dir.join("lib.rs"),
        b"fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join("app.py"), b"def hi():\n    pass\n").unwrap();
    std::fs::write(dir.join("model.rb"), b"def area\n  1\nend\n").unwrap();
    std::fs::write(
        dir.join("app.ts"),
        b"interface Widget {\n  render(): void;\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join("app.js"), b"function greet() {\n  return 1;\n}\n").unwrap();
    std::fs::write(dir.join("deploy.sh"), b"deploy() {\n  echo hi\n}\n").unwrap();
    std::fs::write(dir.join("config.yaml"), b"spec:\n  replicas: 3\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base, _task) = boot_with_repo(&dir, "fixture").await;
    let client = reqwest::Client::new();

    let ok = wait_until_async(Duration::from_secs(15), || {
        let client = client.clone();
        let base = base.clone();
        async move {
            let body: serde_json::Value = client
                .get(format!("{base}/api/repos"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            body["repos"][0]["file_count"].as_u64().unwrap_or(0) >= 7
        }
    })
    .await;
    assert!(ok, "expected the initial boot walk to index all 7 files");

    let body: serde_json::Value = client
        .get(format!("{base}/api/repos"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let repo = &body["repos"][0];
    for (path, lang) in [
        ("lib.rs", "rust"),
        ("app.py", "python"),
        ("model.rb", "ruby"),
        ("app.ts", "typescript"),
        ("app.js", "javascript"),
        ("deploy.sh", "bash"),
        ("config.yaml", "yaml"),
    ] {
        let file: serde_json::Value = client
            .get(format!("{base}/api/file"))
            .query(&[("repo", "fixture"), ("path", path)])
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(file["lang"], lang, "path {path}: {file:?}");
    }
    assert!(repo["symbol_count"].as_u64().unwrap_or(0) >= 3);

    // A TypeScript `tags.scm` definition (interface).
    let ts_hit: serde_json::Value = client
        .get(format!("{base}/api/symbols"))
        .query(&[("repo", "fixture"), ("q", "Widget")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ts_matches = ts_hit["matches"].as_array().unwrap();
    assert!(
        ts_matches
            .iter()
            .any(|m| m["name"] == "Widget" && m["kind"] == "interface" && m["path"] == "app.ts"),
        "expected the TypeScript interface Widget: {ts_matches:?}"
    );

    // A YAML CST-walk key path.
    let yaml_hit: serde_json::Value = client
        .get(format!("{base}/api/symbols"))
        .query(&[("repo", "fixture"), ("q", "spec")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let yaml_matches = yaml_hit["matches"].as_array().unwrap();
    assert!(
        yaml_matches
            .iter()
            .any(|m| m["name"] == "spec" && m["kind"] == "key" && m["path"] == "config.yaml"),
        "expected the YAML key path spec: {yaml_matches:?}"
    );
}

/// V77-P1 (E6) — the boot fast path, at the real HTTP surface. A fixture
/// covering every content-cap tier (a real language, a `.gitignore`d file,
/// an unknown extension, a binary file) settles to EXACT `file_count` and
/// an honest minimum `symbol_count` on its FIRST boot — proving the new
/// oid-fingerprint short-circuit in `ingest::walk_dir` is byte-identical
/// for a `never-seen` corpus, since every file here (nothing is in the
/// store yet) takes the pre-existing read path exactly once.
///
/// The complementary "a SECOND, warm boot skips every unchanged file and
/// leaves `file_count`/`symbol_count` unmoved" claim is proven at the
/// `ingest` unit level instead
/// (`ingest::tests::walks_a_repo_and_classifies_every_tracked_file`,
/// asserting `stats2.skipped_unchanged == stats2.files` on a same-rev
/// re-walk of the SAME `Store`) rather than via a second HTTP boot here:
/// this crate's daemon has no graceful-shutdown API for the live watcher
/// (`sink.rs`'s own module doc — "the dropped `JoinHandle` is a decision,
/// not an oversight... no graceful-drain-on-shutdown design" — and the
/// watcher itself runs a plain background OS THREAD with no cancellation
/// hook of its own). Aborting this test's `JoinHandle` would not
/// necessarily stop that thread while it still holds this SAME `index.db`
/// open, so booting a SECOND `serve_on_random_port_with_paths` against the
/// identical store path from inside one test process risks a flaky
/// `SQLITE_BUSY` race against a daemon this test cannot prove is fully
/// torn down — a real second daemon PROCESS (P6's gitlabhq-mirror harness)
/// does not share that risk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn warm_boot_fixture_settles_to_exact_counts_via_api_repos() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);
    std::fs::write(
        dir.join("lib.rs"),
        b"fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join("app.py"), b"def hi():\n    pass\n").unwrap();
    std::fs::write(dir.join(".gitignore"), b"ignored.rs\n").unwrap();
    std::fs::write(dir.join("ignored.rs"), b"fn ignored() {}\n").unwrap();
    std::fs::write(dir.join("photo.bin"), vec![0xff, 0xd8, 0xff, 0xe0]).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base, _task) = boot_with_repo(&dir, "fixture").await;
    let client = reqwest::Client::new();

    // 4 tracked files: lib.rs, app.py, .gitignore (tier "unknown"), photo.bin
    // (tier "binary"). `ignored.rs` is excluded by `.gitignore` and never
    // reaches `git ls-tree` at all, so it must never be counted.
    let ok = wait_until_async(Duration::from_secs(15), || {
        let client = client.clone();
        let base = base.clone();
        async move {
            let body: serde_json::Value = client
                .get(format!("{base}/api/repos"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            body["repos"][0]["file_count"].as_u64().unwrap_or(0) == 4
        }
    })
    .await;
    assert!(ok, "expected the boot walk to settle at exactly 4 files");

    // `file_count`/`symbol_count` are independent `COUNT(*)` reads over
    // `files`/`symbols` — give the second a moment past the files-row
    // write before asserting on it too.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let body: serde_json::Value = client
        .get(format!("{base}/api/repos"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let repo = &body["repos"][0];
    assert_eq!(
        repo["file_count"].as_u64(),
        Some(4),
        "file_count must count every tier, changed or not: {repo:?}"
    );
    assert!(
        repo["symbol_count"].as_u64().unwrap_or(0) >= 2,
        "expected at least the two functions (lib.rs, app.py): {repo:?}"
    );
}

/// V77-P2 (task 4, E6) — `GET /api/repos` shows `catching_up: true` while
/// the boot walk is in flight and flips to `false` with `settled_at` set
/// once it drains.
///
/// A first version of this test bought "enough time to observe the
/// mid-walk state" purely with a large fixture (3,000 tracked files) and
/// paid for it with real flakiness: measured on this repo's heavily
/// contended shared dev box (several concurrent sibling builds saturating
/// one IO-bound disk under `nice`/`ionice`), real per-file walk throughput
/// fell as low as ~3.6 files/s — a >1-2 order-of-magnitude slowdown from
/// the low-contention case a CI runner should see — which blew even a
/// generous 240s deadline. Host throughput is exactly the thing this test
/// must NOT depend on to pass reliably, so it now uses `sink::
/// test_chunk_delay`'s hook (`KB_CODE_TEST_CHUNK_DELAY_MS`) to force a
/// fixed, host-speed-INDEPENDENT floor on how long the walk takes, and
/// shrinks the fixture to just over one `RECONCILE_CHUNK_SIZE` chunk (two
/// chunks total) so real per-file processing cost — the part still at the
/// mercy of this machine's actual speed — stays small regardless. The
/// daemon returns from `serve_on_random_port_with_paths` the instant its
/// listener is bound, before the boot-walk enqueue task has necessarily
/// even run its first iteration (see `lib.rs::bind_and_spawn`'s doc), so
/// the first `GET /api/repos` this test issues is already racing a walk
/// that has, at best, barely started — the delay hook is what turns that
/// race into a sure thing instead of a coin flip on host speed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catching_up_is_true_during_the_boot_walk_and_settles_once_drained() {
    let _guard = SERIAL.lock().await;
    let repo_tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
    init_repo(&dir);

    // A bit over one RECONCILE_CHUNK_SIZE (256) chunk — two chunks total,
    // so there is always at least one more chunk left after the first
    // completes (the mid-walk window this test asserts on) without a large
    // fixture's real-processing-time cost. Cleared even on an early
    // return/panic is NOT guaranteed here (no RAII guard, matching this
    // file's existing `KB_CODE_TOKEN`/`KB_ALLOW_NO_AUTH` set_var/remove_var
    // convention in `boot.rs`) — a leaked 1000ms-per-chunk floor into a
    // LATER test in this same process would only ever cost that later
    // test a bit of extra wall time, never a false pass/fail, so the
    // small risk is accepted rather than adding new machinery for it.
    const N: usize = 300;
    std::env::set_var("KB_CODE_TEST_CHUNK_DELAY_MS", "1000");
    // One content for all files, so its symbols and highlights are extracted
    // once and the delay hook, not the extraction, sets the walk's length: the
    // first request below must arrive while the walk is still running.
    for i in 0..N {
        std::fs::write(dir.join(format!("gen_{i}.rs")), "fn generated() {}\n").unwrap();
    }
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "c1"]);

    let (_tmp, base, _task) = boot_with_repo(&dir, "fixture").await;
    let client = reqwest::Client::new();

    async fn fetch_repo(client: &reqwest::Client, base: &str) -> serde_json::Value {
        client
            .get(format!("{base}/api/repos"))
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap()["repos"][0]
            .clone()
    }

    let mut saw_catching_up = false;
    let mut saw_null_settled_at_while_catching_up = false;
    // Generous relative to the ~2s the delay hook guarantees (2 chunks
    // x 1000ms) plus this file's usual 10-20s margin for real daemon/OS
    // overhead — not the 240s the pre-delay-hook version needed to survive
    // real per-file throughput on a bad night.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let repo = fetch_repo(&client, &base).await;
        let catching_up = repo["catching_up"].as_bool().unwrap_or(false);
        if catching_up {
            saw_catching_up = true;
            if repo["settled_at"].is_null() {
                saw_null_settled_at_while_catching_up = true;
            }
        } else if saw_catching_up {
            // Settled AFTER we observed it catching up — the transition
            // this test exists to prove.
            assert!(
                repo["settled_at"].as_i64().is_some(),
                "settled_at must be set once catching_up flips false: {repo:?}"
            );
            assert!(
                repo["file_count"].as_u64().unwrap_or(0) >= N as u64,
                "expected the settled walk to have indexed every generated file: {repo:?}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "boot walk never settled within the test deadline \
             (saw_catching_up={saw_catching_up}); last repo entry: {repo:?}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    std::env::remove_var("KB_CODE_TEST_CHUNK_DELAY_MS");

    assert!(
        saw_catching_up,
        "expected to observe catching_up:true at least once during the boot walk \
         of {N} files — the KB_CODE_TEST_CHUNK_DELAY_MS hook above should make \
         this host-speed-independent; if it still flakes, the delay needs to grow"
    );
    assert!(
        saw_null_settled_at_while_catching_up,
        "settled_at must be null while still catching up"
    );
}
