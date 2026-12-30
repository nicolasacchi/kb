//! `kb desk` HTTP-backed tests: offer, update, expire, promote, ls.
use crate::common::{self, canon_dir};

use assert_cmd::Command;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::time::Duration;

async fn boot() -> (tempfile::TempDir, String) {
    boot_with(None, false).await
}

/// `desk_kb` as the config has it; `second` adds the corpus `other`, which is
/// also the upload corpus of the terminals.
async fn boot_with(desk_kb: Option<&str>, second: bool) -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    for name in ["fullscreen-viz.html", "kitchen-sink.html"] {
        std::fs::copy(canon_dir().join(name), source.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    let daemon_name = format!(
        "cli-desk-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), common::kb_section(source));
    if second {
        let other = tmp.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        kb_map.insert(KbName::new("other").unwrap(), common::kb_section(other));
    }
    let mut cfg = common::base_config(&daemon_name, kb_map);
    cfg.terminal.files = second.then(|| kb_core::config::TerminalFilesSection {
        kb: Some("other".to_string()),
        ..Default::default()
    });
    cfg.server.capture = Some(kb_core::config::CaptureSection {
        desk_kb: desk_kb.map(str::to_string),
        ..Default::default()
    });
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    tokio::time::sleep(Duration::from_millis(800)).await;
    (tmp, format!("http://{addr}"))
}

fn kb_cmd(url: &str, args: &[&str]) -> Command {
    let mut full = vec!["desk"];
    full.extend_from_slice(args);
    full.extend_from_slice(&["--daemon", url]);
    let mut cmd = Command::cargo_bin("kb").unwrap();
    cmd.env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
        .args(&full);
    cmd
}

fn run_ok(url: &str, args: &[&str]) -> String {
    let out = kb_cmd(url, args)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    String::from_utf8(out).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_offer_prints_id_permalink_and_wait_hint() {
    let (tmp, url) = boot().await;
    let src = tmp.path().join("draft.md");
    std::fs::write(&src, "# Ticket\n\nbody").unwrap();

    let out = run_ok(
        &url,
        &[
            "offer",
            src.to_str().unwrap(),
            "--as",
            "ticket-123",
            "--kb",
            "smoke",
            "--title",
            "Ticket",
        ],
    );
    assert!(out.contains("ticket-123"), "got: {out}");
    assert!(out.contains("handoff/ticket-123.md"), "got: {out}");
    assert!(out.contains("/a/smoke/"), "got: {out}");
    let hint = format!(
        "kb desk wait --kb smoke --daemon {url} --path handoff/ticket-123.md --once --timeout 900"
    );
    assert!(out.contains(&hint), "got: {out}");
    let written = tmp.path().join("corpus/handoff/ticket-123.md");
    assert!(written.exists(), "missing {}", written.display());
    let body = std::fs::read_to_string(&written).unwrap();
    assert!(body.contains("kb-category: handoff"), "{body}");
    assert!(body.contains("draft"), "{body}");
}

fn refusal(url: &str, args: &[&str]) -> String {
    let out = kb_cmd(url, args).assert().failure().get_output().clone();
    assert!(out.stdout.is_empty(), "{out:?}");
    String::from_utf8(out.stderr).unwrap()
}

/// `kb desk offer` as an agent in a kb terminal of this daemon runs it.
fn offer_in_terminal(url: &str, args: &[&str]) -> String {
    let out = kb_cmd(url, args)
        .env("KB_TERM_ID", "abcd1234")
        .env("KB_SESSION_ID", "sess-home")
        .env("KB_DAEMON_URL", url)
        .env_remove("KB_TERM_DAEMON_URL")
        .env_remove("CLAUDE_JOB_DIR")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    String::from_utf8(out).unwrap()
}

/// With two corpora and `desk_kb` set, no verb of the loop needs `--kb`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_verbs_go_to_the_corpus_the_key_names() {
    let (tmp, url) = boot_with(Some("smoke"), true).await;
    let src = tmp.path().join("draft.md");
    std::fs::write(&src, "# First\n").unwrap();
    let file = src.to_str().unwrap();

    assert_eq!(run_ok(&url, &["where"]), "smoke\n");
    let out = offer_in_terminal(&url, &["offer", file, "--as", "home"]);
    assert!(out.contains("/a/smoke/"), "{out}");
    let seen: Vec<&str> = out.lines().filter(|l| l.contains("kb tell")).collect();
    assert_eq!(seen.len(), 1, "{out}");
    assert!(seen[0].contains("Files tab of this terminal"), "{out}");
    assert!(tmp.path().join("corpus/handoff/home.md").exists());
    assert!(!tmp.path().join("other/handoff").exists());

    let offered: serde_json::Value =
        serde_json::from_str(&run_ok(&url, &["offer", file, "--as", "home", "--json"])).unwrap();
    wait_indexed(&url, offered["id"].as_str().unwrap()).await;
    assert!(run_ok(&url, &["ls"]).contains("handoff/home.md"));
    std::fs::write(&src, "# Second\n").unwrap();
    run_ok(&url, &["update", "handoff/home.md", file]);
    let now = std::fs::read_to_string(tmp.path().join("corpus/handoff/home.md")).unwrap();
    assert!(now.contains("# Second"), "{now}");
    // It ends by itself after a second; what counts is where it watched.
    let heard = kb_cmd(&url, &["wait", "--once", "--timeout", "1"])
        .output()
        .unwrap();
    let heard = String::from_utf8_lossy(&heard.stderr).into_owned();
    assert!(heard.contains("in smoke"), "{heard}");

    // `--kb` still wins. The Files tab lists no draft from the upload corpus,
    // so the answer does not send him there.
    let out = offer_in_terminal(&url, &["offer", file, "--as", "there", "--kb", "other"]);
    assert!(out.contains("in `other` under handoff/"), "{out}");
    assert!(!out.contains("Files tab"), "{out}");
    assert!(tmp.path().join("other/handoff/there.md").exists());
}

/// Nothing chooses a corpus by itself, and the refusal says how to choose one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_without_a_corpus_says_how_to_set_one() {
    let (tmp, url) = boot_with(None, true).await;
    let src = tmp.path().join("draft.md");
    std::fs::write(&src, "# First\n").unwrap();
    let file = src.to_str().unwrap();
    for args in [
        &["offer", file, "--as", "lost"][..],
        &["ls"],
        &["update", "handoff/lost.md", file],
        &["wait", "--once", "--timeout", "1"],
        &["where"],
    ] {
        let why = refusal(&url, args);
        assert!(
            why.contains("desk_kb") && why.contains("[server.capture]"),
            "{args:?}: {why}"
        );
    }
    assert!(!tmp.path().join("corpus/handoff").exists());
    assert!(!tmp.path().join("other/handoff").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_offer_passes_session_and_ttl() {
    let (tmp, url) = boot().await;
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(cache.join("kb")).unwrap();
    std::fs::write(cache.join("kb/current-session"), "sess-desk-1\n").unwrap();
    let src = tmp.path().join("draft.md");
    std::fs::write(&src, "# S\n").unwrap();

    let out = kb_cmd(
        &url,
        &[
            "offer",
            src.to_str().unwrap(),
            "--as",
            "sess-ttl",
            "--kb",
            "smoke",
            "--ttl",
            "45m",
            "--json",
        ],
    )
    .env("XDG_CACHE_HOME", &cache)
    // The current-session file must be the only session source: an ambient
    // Claude Code session in the developer's env would otherwise win.
    .env_remove("KB_SESSION_ID")
    .env_remove("KB_SESSIONS_DIR")
    .env_remove("CLAUDE_CODE_SESSION_ID")
    .env_remove("CLAUDECODE")
    .assert()
    .success()
    .get_output()
    .stdout
    .clone();
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("\"created\": true") || out.contains("\"created\":true"),
        "{out}"
    );
    let written = std::fs::read_to_string(tmp.path().join("corpus/handoff/sess-ttl.md")).unwrap();
    assert!(written.contains("kb-session: sess-desk-1"), "{written}");
    assert!(written.contains("kb-expires-at:"), "{written}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_offer_ttl_garbage_fails_locally() {
    let err = Command::cargo_bin("kb")
        .unwrap()
        .args(["desk", "offer", "-", "--as", "x", "--ttl", "nope"])
        .write_stdin("# hi\n")
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    let err = String::from_utf8_lossy(&err);
    assert!(err.contains("ttl"), "got: {err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_update_replaces_bytes() {
    let (tmp, url) = boot().await;
    let src = tmp.path().join("draft.md");
    std::fs::write(&src, "# First\n").unwrap();
    let offered = run_ok(
        &url,
        &[
            "offer",
            src.to_str().unwrap(),
            "--as",
            "upd",
            "--kb",
            "smoke",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&offered).unwrap();
    let id = v["id"].as_str().unwrap().to_string();

    let client = reqwest::Client::new();
    common::poll_until(&format!("desk artifact {id} indexed"), || {
        let client = &client;
        let url = url.clone();
        let id = id.clone();
        async move {
            let resp = client
                .get(format!("{url}/api/kb/smoke/docs/{id}"))
                .send()
                .await
                .ok()?;
            if resp.status().is_success() {
                Some(())
            } else {
                None
            }
        }
    })
    .await;

    let src2 = tmp.path().join("draft2.md");
    std::fs::write(&src2, "# Second\n").unwrap();
    let out = run_ok(
        &url,
        &[
            "update",
            &id,
            src2.to_str().unwrap(),
            "--kb",
            "smoke",
            "--json",
        ],
    );
    assert!(out.contains(&id), "{out}");
    let written = std::fs::read_to_string(tmp.path().join("corpus/handoff/upd.md")).unwrap();
    assert!(written.contains("# Second"), "{written}");
}

/// The desk is watched before there is a draft on it, and a draft offered
/// later is followed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_wait_hears_about_a_draft_offered_later() {
    use std::io::{BufRead, BufReader};
    let (tmp, url) = boot().await;
    let mut wait = std::process::Command::new(assert_cmd::cargo::cargo_bin("kb"))
        .args(["desk", "wait", "--once", "--json", "--timeout", "90"])
        .args(["--daemon", &url])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut started = String::new();
    BufReader::new(wait.stderr.as_mut().unwrap())
        .read_line(&mut started)
        .unwrap();
    assert!(started.contains("watching 0 artifact(s)"), "{started}");

    let src = tmp.path().join("draft.md");
    std::fs::write(&src, "# Later\n").unwrap();
    let offered = run_ok(
        &url,
        &["offer", src.to_str().unwrap(), "--as", "later", "--json"],
    );
    let v: serde_json::Value = serde_json::from_str(&offered).unwrap();
    let id = v["id"].as_str().unwrap();
    wait_indexed(&url, id).await;
    let add = reqwest::Client::new()
        .post(format!("{url}/api/kb/smoke/review/{id}/comments"))
        .json(&serde_json::json!({
            "body": "heard?", "author": "you", "anchor": {"kind": "file"}
        }))
        .send()
        .await
        .unwrap();
    assert!(add.status().is_success());

    let out = tokio::task::spawn_blocking(move || wait.wait_with_output().unwrap())
        .await
        .unwrap();
    let out = String::from_utf8(out.stdout).unwrap();
    assert!(out.contains("heard?"), "{out}");
    assert!(out.contains("handoff/later.md"), "{out}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_expire_refuses_open_comments() {
    let (tmp, url) = boot().await;
    let src = tmp.path().join("draft.md");
    std::fs::write(&src, "# C\n").unwrap();
    let offered = run_ok(
        &url,
        &[
            "offer",
            src.to_str().unwrap(),
            "--as",
            "exp",
            "--kb",
            "smoke",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&offered).unwrap();
    let id = v["id"].as_str().unwrap().to_string();

    wait_indexed(&url, &id).await;
    let client = reqwest::Client::new();
    let add = client
        .post(format!("{url}/api/kb/smoke/review/{id}/comments"))
        .json(&serde_json::json!({
            "body": "please fix",
            "author": "you",
            "anchor": {"kind": "file"}
        }))
        .send()
        .await
        .unwrap();
    assert!(
        add.status().is_success(),
        "add comment: {}",
        add.text().await.unwrap_or_default()
    );

    let err = kb_cmd(&url, &["expire", &id, "--kb", "smoke", "--yes"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    let err = String::from_utf8_lossy(&err);
    assert!(err.contains("open comment"), "got: {err}");
    assert!(tmp.path().join("corpus/handoff/exp.md").exists());

    run_ok(&url, &["expire", &id, "--kb", "smoke", "--force", "--yes"]);
    assert!(!tmp.path().join("corpus/handoff/exp.md").exists());
}

async fn wait_indexed(url: &str, id: &str) {
    let client = reqwest::Client::new();
    common::poll_until(&format!("desk artifact {id} indexed"), || {
        let client = &client;
        let url = url.to_string();
        let id = id.to_string();
        async move {
            let resp = client
                .get(format!("{url}/api/kb/smoke/docs/{id}"))
                .send()
                .await
                .ok()?;
            if resp.status().is_success() {
                Some(())
            } else {
                None
            }
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_promote_moves_and_drops_draft_tag() {
    let (tmp, url) = boot().await;
    let src = tmp.path().join("draft.md");
    std::fs::write(&src, "# Promo\n\nbody").unwrap();
    let offered = run_ok(
        &url,
        &[
            "offer",
            src.to_str().unwrap(),
            "--as",
            "promo",
            "--kb",
            "smoke",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&offered).unwrap();
    let old_id = v["id"].as_str().unwrap().to_string();
    wait_indexed(&url, &old_id).await;

    let out = run_ok(
        &url,
        &[
            "promote",
            &old_id,
            "--to",
            "notes/promo.md",
            "--category",
            "note",
            "--kb",
            "smoke",
            "--json",
        ],
    );
    let body: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(body["kb"], "smoke");
    assert_eq!(body["old_id"], old_id);
    assert_eq!(body["old_source_relative"], "handoff/promo.md");
    assert_eq!(body["source_relative"], "notes/promo.md");
    let new_id = body["new_id"].as_str().unwrap();
    assert!(!new_id.is_empty());
    assert_ne!(new_id, old_id);
    assert!(
        body["url"]
            .as_str()
            .unwrap()
            .contains("/a/smoke/notes/promo.md"),
        "{out}"
    );

    assert!(!tmp.path().join("corpus/handoff/promo.md").exists());
    let dest = tmp.path().join("corpus/notes/promo.md");
    assert!(dest.exists(), "missing {}", dest.display());
    let written = std::fs::read_to_string(&dest).unwrap();
    assert!(written.contains("kb-category: note"), "{written}");
    let tags_line = written
        .lines()
        .find(|l| l.starts_with("kb-tags:"))
        .unwrap_or("");
    assert!(
        !tags_line.split([',', ' ', ':']).any(|t| t == "draft"),
        "draft tag still present: {written}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_promote_refuses_non_handoff_source() {
    let (_tmp, url) = boot().await;
    let client = reqwest::Client::new();
    common::poll_until("kitchen-sink indexed", || {
        let client = &client;
        let url = url.clone();
        async move {
            let resp = client
                .get(format!("{url}/api/kb/smoke/lookup?q=kitchen-sink.html"))
                .send()
                .await
                .ok()?;
            let body: serde_json::Value = resp.json().await.ok()?;
            if body["kind"].as_str() == Some("exact")
                || body["kind"].as_str() == Some("unique_suffix")
            {
                Some(())
            } else {
                None
            }
        }
    })
    .await;

    let err = kb_cmd(
        &url,
        &[
            "promote",
            "kitchen-sink.html",
            "--to",
            "notes/x.md",
            "--kb",
            "smoke",
        ],
    )
    .assert()
    .failure()
    .get_output()
    .stderr
    .clone();
    let err = String::from_utf8_lossy(&err);
    assert!(err.contains("not a desk artifact"), "got: {err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_promote_refuses_to_handoff() {
    let err = kb_cmd(
        "http://127.0.0.1:9",
        &[
            "promote",
            "abc123def456",
            "--to",
            "handoff/x.md",
            "--kb",
            "smoke",
        ],
    )
    .assert()
    .failure()
    .get_output()
    .stderr
    .clone();
    let err = String::from_utf8_lossy(&err);
    assert!(err.contains("handoff/"), "got: {err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_ls_rides_aggregate_and_all() {
    let (tmp, url) = boot().await;
    let src = tmp.path().join("draft.md");
    std::fs::write(&src, "# Ls\n").unwrap();
    let offered = run_ok(
        &url,
        &[
            "offer",
            src.to_str().unwrap(),
            "--as",
            "listed",
            "--kb",
            "smoke",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&offered).unwrap();
    let id = v["id"].as_str().unwrap().to_string();
    wait_indexed(&url, &id).await;

    let json_out = run_ok(&url, &["ls", "--kb", "smoke", "--json"]);
    let body: serde_json::Value = serde_json::from_str(&json_out).unwrap();
    assert!(body.get("items").is_some(), "wire shape: {json_out}");
    assert!(body.get("attention").is_some(), "wire shape: {json_out}");
    let items = body["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|i| i["source_relative"] == "handoff/listed.md"),
        "{json_out}"
    );
    assert!(
        items.iter().all(|i| i["source_relative"]
            .as_str()
            .unwrap_or("")
            .starts_with("handoff/")),
        "{json_out}"
    );

    let all_out = run_ok(&url, &["ls", "--all", "--json"]);
    let all_body: serde_json::Value = serde_json::from_str(&all_out).unwrap();
    let all_items = all_body["items"].as_array().unwrap();
    assert!(all_items.iter().any(|i| i["kb"] == "smoke"), "{all_out}");

    let human = run_ok(&url, &["ls", "--kb", "smoke"]);
    assert!(human.contains("handoff/listed.md"), "{human}");
    assert!(human.contains("attention:"), "{human}");
    assert!(
        human.contains('*') || human.contains("never-opened"),
        "{human}"
    );
}

/// Offer `text` as `<slug>.<ext>`, wait until it is indexed, return its id.
async fn offer(
    tmp: &tempfile::TempDir,
    url: &str,
    slug: &str,
    ext: &str,
    text: &str,
    extra: &[&str],
) -> String {
    let src = tmp.path().join(format!("{slug}-src.{ext}"));
    std::fs::write(&src, text).unwrap();
    let mut args = vec!["offer", src.to_str().unwrap(), "--as", slug];
    args.extend_from_slice(&["--kb", "smoke", "--json"]);
    args.extend_from_slice(extra);
    let out: serde_json::Value = serde_json::from_str(&run_ok(url, &args)).unwrap();
    let id = out["id"].as_str().unwrap().to_string();
    wait_indexed(url, &id).await;
    id
}

fn run_err(url: &str, args: &[&str]) -> String {
    let out = kb_cmd(url, args).assert().failure();
    String::from_utf8_lossy(&out.get_output().stderr).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_expire_deletes_only_the_named_draft() {
    let (tmp, url) = boot().await;
    let corpus = tmp.path().join("corpus");
    let old_id = offer(&tmp, &url, "keep", "html", "<h1>Keep</h1>", &[]).await;

    let expire = |target: &str| {
        run_err(
            &url,
            &["expire", target, "--kb", "smoke", "--yes", "--force"],
        )
    };
    let err = expire("kitchen-sink.html");
    assert!(err.contains("not under handoff/"), "{err}");
    assert!(corpus.join("kitchen-sink.html").exists());

    run_ok(
        &url,
        &[
            "promote",
            "handoff/keep.html",
            "--to",
            "notes/keep.html",
            "--kb",
            "smoke",
        ],
    );
    for target in ["handoff/keep.html", "/handoff/keep.html", &old_id] {
        let err = expire(target);
        assert!(err.contains("moved to notes/keep.html"), "{target}: {err}");
        assert!(corpus.join("notes/keep.html").exists(), "{target}");
    }

    // The slug is free again: the draft that has it now is the one to delete.
    offer(&tmp, &url, "keep", "html", "<h1>Next</h1>", &[]).await;
    run_ok(
        &url,
        &["expire", "handoff/keep.html", "--kb", "smoke", "--yes"],
    );
    assert!(!corpus.join("handoff/keep.html").exists());
    assert!(corpus.join("notes/keep.html").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_update_keeps_the_marks_of_the_draft() {
    let (tmp, url) = boot().await;
    let line = |text: &str, name: &str| -> String {
        let found: Vec<&str> = text.lines().filter(|l| l.contains(name)).collect();
        assert_eq!(found.len(), 1, "{name} once in: {text}");
        found[0].to_string()
    };
    for (ext, first, second) in [
        ("md", "# First\n", "# Second\n"),
        ("html", "<h1>First</h1>\n", "<h1>Second</h1>\n"),
    ] {
        let extra = ["--ttl", "24h", "--tags", "topic"];
        let id = offer(&tmp, &url, "upd", ext, first, &extra).await;
        let draft = tmp.path().join(format!("corpus/handoff/upd.{ext}"));
        let read = || std::fs::read_to_string(&draft).unwrap();
        let offered = read();
        let next = tmp.path().join(format!("next.{ext}"));
        std::fs::write(&next, second).unwrap();
        let next = next.to_str().unwrap();

        // Twice: the marks must not pile up either.
        for _ in 0..2 {
            run_ok(&url, &["update", &id, next, "--kb", "smoke"]);
        }
        let updated = read();
        assert!(
            updated.contains("Second") && !updated.contains("First"),
            "{updated}"
        );
        for name in ["kb-category", "kb-tags", "kb-capture-at", "kb-expires-at"] {
            assert_eq!(line(&updated, name), line(&offered, name));
        }

        run_ok(&url, &["update", &id, next, "--kb", "smoke", "--ttl", "7d"]);
        let renewed = read();
        assert_ne!(
            line(&renewed, "kb-expires-at"),
            line(&offered, "kb-expires-at")
        );
        assert_eq!(line(&renewed, "kb-tags"), line(&offered, "kb-tags"));

        // Offered again without --ttl.
        offer(&tmp, &url, "upd", ext, first, &[]).await;
        assert_eq!(
            line(&read(), "kb-expires-at"),
            line(&renewed, "kb-expires-at")
        );
    }

    // Not a draft: refused, and the file stays as it was.
    let other = tmp.path().join("corpus/kitchen-sink.html");
    let before = std::fs::read(&other).unwrap();
    let next = tmp.path().join("next.html");
    let args = ["update", "kitchen-sink.html", next.to_str().unwrap()];
    let err = run_err(&url, &[&args[..], &["--kb", "smoke"]].concat());
    assert!(err.contains("not under handoff/"), "{err}");
    assert_eq!(std::fs::read(&other).unwrap(), before);

    // The route itself, without `restamp`, stays a plain replace.
    let id = offer(&tmp, &url, "plain", "md", "# First\n", &[]).await;
    let part = reqwest::multipart::Part::text("# Raw\n").file_name("raw.md");
    let resp = reqwest::Client::new()
        .put(format!("{url}/api/kb/smoke/artifacts/{id}/content"))
        .multipart(reqwest::multipart::Form::new().part("files", part))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success());
    let raw = std::fs::read_to_string(tmp.path().join("corpus/handoff/plain.md")).unwrap();
    assert_eq!(raw, "# Raw\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_refuses_text_that_is_not_utf8() {
    let (tmp, url) = boot().await;
    let handoff = tmp.path().join("corpus/handoff");
    for (ext, good, bad) in [
        ("md", "# Good\n", &b"# Caf\xe9\n"[..]),
        ("html", "<h1>Good</h1>\n", &b"<h1>Caf\xe9</h1>\n"[..]),
    ] {
        let id = offer(&tmp, &url, "enc", ext, good, &[]).await;
        let draft = handoff.join(format!("enc.{ext}"));
        let before = std::fs::read(&draft).unwrap();
        let src = tmp.path().join(format!("latin1.{ext}"));
        std::fs::write(&src, bad).unwrap();
        let src = src.to_str().unwrap();

        // An update, an offer over the draft, and an offer of a new one.
        for args in [
            ["update", &id, src].to_vec(),
            ["offer", src, "--as", "enc"].to_vec(),
            ["offer", src, "--as", "enc-new"].to_vec(),
        ] {
            let err = run_err(&url, &[&args[..], &["--kb", "smoke"]].concat());
            assert!(err.contains("not valid UTF-8"), "{args:?}: {err}");
        }
        assert_eq!(std::fs::read(&draft).unwrap(), before);
        assert!(!handoff.join(format!("enc-new.{ext}")).exists());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_promote_leaves_no_draft_marks_and_keeps_the_file_type() {
    let (tmp, url) = boot().await;
    let corpus = tmp.path().join("corpus");
    let html =
        "<head><title>T</title><meta name=\"kb-tags\" content=\"R&amp;D, Own_Tag\"></head><p>x</p>";
    for (ext, text, tags) in [
        ("md", "# T\n", "source:upload, from:cli, x-y"),
        (
            "html",
            html,
            "R&amp;D, Own_Tag, source:upload, from:cli, x-y",
        ),
    ] {
        let id = offer(
            &tmp,
            &url,
            "fin",
            ext,
            text,
            &["--ttl", "1h", "--tags", "x-y"],
        )
        .await;
        let wrong = if ext == "md" {
            "notes/fin.html"
        } else {
            "notes/fin.md"
        };
        let err = run_err(&url, &["promote", &id, "--to", wrong, "--kb", "smoke"]);
        assert!(err.contains("file type"), "{err}");
        assert!(!corpus.join(wrong).exists());
        assert!(corpus.join(format!("handoff/fin.{ext}")).exists());

        let to = format!("done/fin.{ext}");
        run_ok(&url, &["promote", &id, "--to", &to, "--kb", "smoke"]);
        let done = std::fs::read_to_string(corpus.join(&to)).unwrap();
        for gone in ["handoff", "kb-expires-at", "draft"] {
            assert!(!done.contains(gone), "{gone}: {done}");
        }
        assert!(done.contains(tags), "{done}");
        assert!(done.contains("kb-capture-at"), "{done}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_promote_can_keep_the_draft_tag_alone() {
    let (tmp, url) = boot().await;
    let id = offer(&tmp, &url, "wip", "md", "# T\n", &["--ttl", "1h"]).await;
    let args = ["promote", &id, "--to", "notes/wip.md", "--keep-draft-tag"];
    run_ok(&url, &[&args[..], &["--kb", "smoke"]].concat());
    let done = std::fs::read_to_string(tmp.path().join("corpus/notes/wip.md")).unwrap();
    assert!(done.contains("draft"), "{done}");
    assert!(
        !done.contains("kb-category") && !done.contains("kb-expires-at"),
        "{done}"
    );
}
