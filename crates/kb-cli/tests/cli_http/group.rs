//! `kb group` against the real daemon: the answers and refusals the CLI turns into
//! sentences have the shape it reads. What a verified session gets is pinned by
//! kb-server's `tests/terms_gate.rs`.
use crate::common;

use assert_cmd::Command;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::json;
use std::collections::BTreeMap;

/// A daemon with this `groups.json`, or with none.
async fn boot(groups: Option<serde_json::Value>) -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    let daemon_name = format!(
        "cli-group-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), common::kb_section(source));
    let cfg = common::base_config(&daemon_name, kb_map);
    let paths = KbPaths::rooted_at(tmp.path(), &daemon_name);
    if let Some(groups) = groups {
        let file = paths.groups_file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, groups.to_string()).unwrap();
    }
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    let url = format!("http://{addr}");
    let client = reqwest::Client::new();
    common::poll_until("daemon /api/identity", || {
        let get = client.get(format!("{url}/api/identity"));
        async move { get.send().await.ok()?.status().is_success().then_some(()) }
    })
    .await;
    (tmp, url)
}

/// `kb group ARGS` in the terminal `term`; the exit code and what it printed.
fn group(tmp: &tempfile::TempDir, url: &str, term: &str, args: &[&str]) -> (i32, String) {
    let mut cmd = Command::cargo_bin("kb").unwrap();
    cmd.env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
        .env("XDG_CACHE_HOME", tmp.path().join("xdg"))
        .env("KB_CONFIG_DIR", tmp.path().join("config"))
        .env("KB_TERM_ID", term);
    for name in [
        "KB_TERM_DAEMON_URL",
        "KB_SESSION_ID",
        "CLAUDE_CODE_SESSION_ID",
        "GROK_SESSION_ID",
    ] {
        cmd.env_remove(name);
    }
    let out = cmd
        .arg("group")
        .args(args)
        .args(["--daemon", url])
        .output()
        .unwrap();
    let said = [out.stdout, out.stderr].concat();
    (
        out.status.code().unwrap(),
        String::from_utf8(said).unwrap().trim_end().to_string(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn without_groups_an_agent_reads_how_one_is_made() {
    let (tmp, url) = boot(None).await;
    let (code, said) = group(&tmp, &url, "abcd1234", &[]);
    assert_eq!(code, 0, "{said}");
    assert_eq!(
        said,
        "No groups yet. The operator makes them on the Terminals page, or an agent with \
         kb group new \"<short name>\".\n\
         This terminal: in no group. It is listed under its project."
    );
    let (code, said) = group(&tmp, &url, "abcd1234", &["list", "--hint"]);
    assert_eq!(code, 0, "{said}");
    assert!(
        said.starts_with("This terminal is in no group yet, and no group is open."),
        "{said}"
    );
    // No session runs in that terminal, so nobody is confirmed.
    for args in [["join", "Corpora"], ["new", "Corpora"]] {
        let (code, said) = group(&tmp, &url, "abcd1234", &args);
        assert_eq!(code, 3, "{said}");
        assert_eq!(
            said,
            "not changed: kb cannot confirm that this command comes from the session in \
             this terminal."
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_and_the_start_text_follow_the_file() {
    let at = |group: serde_json::Value, by: &str| json!({"group": group, "by": by, "harness": "omp", "at_unix": 50, "written_unix": 50});
    let groups = json!({
        "schema": "kb-groups/1",
        "rev": 4,
        "groups": [
            {"id": "g_0123456789ab", "name": "Rowing club", "created_unix": 10},
            {"id": "g_0123456789ac", "name": "Corpora", "created_unix": 20},
            {"id": "g_0123456789ad", "name": "Old work", "created_unix": 5, "closed_unix": 9},
        ],
        "sessions": {},
        "terms": {
            "placed1": at(json!("g_0123456789ac"), "command"),
            "project1": at(json!(null), "you"),
        },
    });
    let (tmp, url) = boot(Some(groups)).await;
    for (term, last) in [
        ("placed1", "in \"Corpora\", placed by omp."),
        ("project1", "by project, chosen by the operator."),
        ("empty1", "in no group. It is listed under its project."),
    ] {
        let (code, said) = group(&tmp, &url, term, &["list"]);
        assert_eq!(code, 0, "{said}");
        assert_eq!(said, format!("Corpora\nRowing club\nThis terminal: {last}"));
        let (code, said) = group(&tmp, &url, term, &["list", "--hint"]);
        assert_eq!(code, 0, "{said}");
        if term == "empty1" {
            assert!(
                said.contains("\"Corpora\", \"Rowing club\". Once"),
                "{said}"
            );
        } else {
            assert_eq!(said, "");
        }
    }
}
