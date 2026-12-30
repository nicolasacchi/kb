//! `GET /api/metrics/usage`: which routes are called, kept across restarts.

use crate::common;

use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use serde_json::Value;

fn config(usage_counts: bool) -> KbConfig {
    let mut config = KbConfig::default();
    config.server.usage_counts = usage_counts;
    config
}

async fn usage(base: &str) -> Value {
    let answer = reqwest::get(format!("{base}/api/metrics/usage")).await;
    let answer = answer.unwrap();
    assert_eq!(answer.status(), 200);
    answer.json().await.unwrap()
}

fn row<'a>(body: &'a Value, route: &str) -> Option<&'a Value> {
    let rows = body["routes"].as_array().unwrap();
    rows.iter().find(|r| r["route"] == route)
}

/// The list the counts are kept under is the generated route table. A route the
/// reader of `router.rs` misses would be neither counted nor listed as unused.
#[test]
fn the_known_routes_are_the_documented_ones() {
    let mut table: Vec<String> = include_str!("../../../../docs/api-routes.md")
        .lines()
        .filter_map(|l| {
            let mut cells = l.strip_prefix("| ")?.split(" | ");
            let (method, path) = (cells.next()?, cells.next()?);
            Some(format!(
                "{method} {}",
                path.strip_prefix('`')?.strip_suffix('`')?
            ))
        })
        .collect();
    table.sort();
    assert!(table.len() > 90, "read only {} routes", table.len());
    assert_eq!(kb_server::usage_counts::api_routes(), table);
}

#[tokio::test]
async fn requests_are_counted_without_what_was_asked_for() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "usage");
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(config(true), paths)
        .await
        .unwrap();
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();
    for (path, header, value) in [
        (
            "/api/kb/private-name/docs?q=private-words",
            "x-requested-by",
            "kb-cli",
        ),
        ("/api/kb/private-name/docs", "user-agent", "Mozilla/5.0"),
        ("/api/kb/private-name/docs", "user-agent", "curl/8"),
        ("/api/private-path", "user-agent", "curl/8"),
    ] {
        let ask = client.get(format!("{base}{path}")).header(header, value);
        ask.send().await.unwrap();
    }
    let body = usage(&base).await;
    assert_eq!(body["schema"], "kb-usage/1");
    assert_eq!(body["daemon"], "usage");
    assert_eq!(body["enabled"], true);
    assert_eq!(body["counted_since"], body["to"]);
    let docs = row(&body, "GET /api/kb/{kb}/docs").expect("counted");
    assert_eq!(docs["calls"], 3);
    assert_eq!(
        docs["callers"],
        serde_json::json!({"cli": 1, "unknown": 1, "web": 1})
    );
    let unused = body["unused"].as_array().unwrap();
    assert!(unused.iter().any(|r| r == "GET /api/stats"), "{unused:?}");
    assert!(!unused.iter().any(|r| r == "GET /api/kb/{kb}/docs"));
    assert!(!body.to_string().contains("private"), "{body}");
}

#[tokio::test]
async fn switched_off_it_counts_nothing_and_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "usage");
    let dir = paths.usage_counts_dir();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(config(false), paths)
        .await
        .unwrap();
    let base = format!("http://{addr}");
    reqwest::get(format!("{base}/api/kbs")).await.unwrap();
    let body = usage(&base).await;
    assert_eq!(body["enabled"], false);
    assert_eq!(body["routes"], serde_json::json!([]));
    assert_eq!(body["unused"], serde_json::json!([]));
    assert!(!dir.exists());
}

/// The daemon as it really runs: a stop writes the counts, the next start goes
/// on from them.
#[tokio::test]
async fn a_stop_saves_the_counts_and_the_next_start_goes_on() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "usage");
    let mut calls = Vec::new();
    for _ in 0..2 {
        let mut config = config(true);
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], common::free_port()));
        config.server.addr = addr.to_string();
        let daemon = kb_server::serve_with_paths(config, paths.config_file(), paths.clone());
        let use_and_stop = async {
            common::wait_http_up(addr).await;
            let base = format!("http://{addr}");
            reqwest::get(format!("{base}/api/users")).await.unwrap();
            let body = usage(&base).await;
            let stop = reqwest::Client::new().post(format!("{base}/api/shutdown"));
            assert_eq!(stop.send().await.unwrap().status(), 202);
            row(&body, "GET /api/users").unwrap()["calls"].clone()
        };
        let (stopped, counted) = tokio::join!(daemon, use_and_stop);
        stopped.unwrap();
        calls.push(counted);
        assert!(paths.usage_counts_dir().is_dir(), "nothing was saved");
    }
    assert_eq!(calls, [1, 2]);
}

#[tokio::test]
async fn a_page_opening_is_counted_under_its_word_and_device() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "usage");
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(config(true), paths)
        .await
        .unwrap();
    let base = format!("http://{addr}");
    let url = format!("{base}/api/metrics/page");
    let client = reqwest::Client::new();

    let long = format!(
        r#"{{"page":"worklog","device":"phone"{}}}"#,
        " ".repeat(256)
    );
    for bad in [
        r#"{"page":"private-page","device":"phone"}"#,
        r#"{"page":"worklog","device":"private-device"}"#,
        r#"{"page":"worklog","device":"phone","path":"/a/private"}"#,
        "private words",
        long.as_str(),
    ] {
        let answer = client.post(&url).body(bad.to_string()).send().await;
        assert_eq!(answer.unwrap().status(), 400, "{bad}");
    }
    // A page that shows an artifact may not say what the operator opened.
    let artifact = client
        .post(&url)
        .header("origin", "http://kb--abc.artifacts.localhost")
        .json(&serde_json::json!({"page": "worklog", "device": "phone"}))
        .send()
        .await
        .unwrap();
    assert_eq!(artifact.status(), 403);
    assert_eq!(usage(&base).await["pages"], serde_json::json!([]));

    for device in ["computer", "computer", "phone"] {
        let ok = client
            .post(&url)
            .header("x-requested-by", "kb-spa")
            .json(&serde_json::json!({"page": "worklog", "device": device}))
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), 204);
    }
    let body = usage(&base).await;
    let pages = body["pages"].as_array().unwrap();
    assert_eq!(pages.len(), 1, "{body}");
    assert_eq!(pages[0]["page"], "worklog");
    assert_eq!(pages[0]["opens"], 3);
    assert_eq!(
        pages[0]["devices"],
        serde_json::json!({"phone": 1, "computer": 2})
    );
    assert_eq!(pages[0]["days"][body["to"].as_str().unwrap()], 3);
    assert!(row(&body, "PAGE worklog").is_none());
    let unused = body["unused"].as_array().unwrap();
    assert!(!unused
        .iter()
        .any(|r| r.as_str().unwrap().starts_with("PAGE")));
    assert!(!body.to_string().contains("private"), "{body}");
}

#[tokio::test]
async fn switched_off_a_page_opening_is_taken_and_not_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "usage");
    let dir = paths.usage_counts_dir();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(config(false), paths)
        .await
        .unwrap();
    let base = format!("http://{addr}");
    let answer = reqwest::Client::new()
        .post(format!("{base}/api/metrics/page"))
        .json(&serde_json::json!({"page": "worklog", "device": "phone"}))
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 204);
    assert_eq!(usage(&base).await["pages"], serde_json::json!([]));
    assert!(!dir.exists());
}
