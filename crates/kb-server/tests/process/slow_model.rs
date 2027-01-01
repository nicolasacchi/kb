//! The daemon answers while its embedding model still loads: a large model takes
//! a minute on a busy disk. The model here is a script that is ready once a file
//! exists.

use crate::common::{free_port, ServerProc};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EMBEDDER: &str = r#"#!/bin/sh
vec=$(awk 'BEGIN{printf "["; for(i=0;i<384;i++){printf "%s%s", (i?",":""), (i==0?"1.0":"0.0")} printf "]"}')
while [ ! -e "$KB_FAKE_MODEL_LOADED" ]; do sleep 0.1; done
printf '{"kind":"ready","model":"bge-small-en-v1.5","dim":384}\n'
while IFS= read -r line; do
  case "$line" in
    *'"kind":"shutdown"'*) exit 0 ;;
    *'"kind":"embed"'*)
      rid=$(printf '%s' "$line" | sed 's/.*"req_id":\([0-9][0-9]*\).*/\1/')
      printf '{"kind":"embed_ok","req_id":%s,"vectors":[%s]}\n' "$rid" "$vec"
      ;;
  esac
done
"#;

/// Ask until `done` accepts the answer.
async fn poll(
    server: &mut ServerProc,
    url: &str,
    what: &str,
    done: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let client = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let mut seen = String::from("no answer");
        if let Ok(r) = client.get(url).send().await {
            let body: serde_json::Value = r.json().await.unwrap();
            if done(&body) {
                return body;
            }
            seen = body.to_string();
        }
        assert!(
            server.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
            "{what}: {seen}; stderr:\n{}",
            server.stderr()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn the_daemon_answers_before_its_model_is_loaded() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let script = home.join("embedder.sh");
    std::fs::write(&script, EMBEDDER).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let loaded = home.join("model-loaded");
    let port = free_port();
    let mut config = format!("[server]\naddr = \"127.0.0.1:{port}\"\n");
    for kb in ["one", "two"] {
        let corpus = home.join(kb);
        std::fs::create_dir_all(&corpus).unwrap();
        std::fs::write(
            corpus.join("reeds.html"),
            "<!doctype html><html><head><title>Reeds</title></head><body><p>zigzag</p></body></html>",
        )
        .unwrap();
        config += &format!(
            "[kb.{kb}]\npath = \"{}\"\nembedding_model = \"bge-small-en-v1.5\"\n",
            corpus.display()
        );
    }
    let config_path = home.join("kb.toml");
    std::fs::write(&config_path, config).unwrap();
    let stderr_path = home.join("server-stderr.log");
    let child = Command::new(env!("CARGO_BIN_EXE_kb-server"))
        .env("KB_HOME", home)
        .env("KB_EMBEDDER_BIN", &script)
        .env("KB_FAKE_MODEL_LOADED", &loaded)
        .arg("--config")
        .arg(&config_path)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&stderr_path).unwrap())
        .spawn()
        .unwrap();
    let mut server = ServerProc { child, stderr_path };
    let base = format!("http://127.0.0.1:{port}");
    let search = format!("{base}/api/search?q=zigzag&scope=all&mode=hybrid");
    let metrics = format!("{base}/api/metrics");

    // Every kb is there, a search says that its vector half is missing, and the
    // metrics say so too.
    let kbs = poll(&mut server, &format!("{base}/api/kbs"), "kbs", |_| true).await;
    assert_eq!(kbs.as_array().unwrap().len(), 2, "{kbs}");
    let one = format!("{base}/api/search?q=zigzag&scope=one&kb=one&mode=hybrid");
    let early = poll(&mut server, &one, "search", |_| true).await;
    assert!(!early["degraded"].as_array().unwrap().is_empty(), "{early}");
    poll(&mut server, &metrics, "a loading model is degraded", |b| {
        b["embedder_degraded"] == true
    })
    .await;

    // The model is loaded: both documents get in, and nothing is missing.
    std::fs::write(&loaded, "").unwrap();
    poll(&mut server, &search, "both documents, by vector too", |b| {
        b["hits"].as_array().is_some_and(|r| r.len() == 2) && b["degraded"].is_null()
    })
    .await;
    let after = poll(&mut server, &metrics, "a loaded model is healthy", |b| {
        b["embedder_degraded"] == false
    })
    .await;
    assert_eq!(after["embedder_respawn_count"], 0, "{after}");
}

/// Says which model it is, and writes down when it is started and when asked.
const TWO_MODELS: &str = r#"#!/bin/sh
echo "start $2" >> "$KB_FAKE_MODEL_LOG"
sleep 1
printf '{"kind":"ready","model":"%s","dim":4}\n' "$2"
while IFS= read -r line; do
  case "$line" in
    *'"kind":"shutdown"'*) exit 0 ;;
    *'"kind":"embed"'*)
      echo "asked $2" >> "$KB_FAKE_MODEL_LOG"
      rid=$(printf '%s' "$line" | sed 's/.*"req_id":\([0-9][0-9]*\).*/\1/')
      printf '{"kind":"embed_ok","req_id":%s,"vectors":[[1.0,0.0,0.0,0.0]]}\n' "$rid"
      ;;
  esac
done
"#;

/// Nobody searches here and there is nothing to index: every line in the log is
/// the daemon's own doing. One model after the other, each asked once.
#[tokio::test]
async fn each_model_is_asked_once_before_anybody_searches() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let script = home.join("embedder.sh");
    std::fs::write(&script, TWO_MODELS).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let log = home.join("models.log");
    let port = free_port();
    let mut config = format!("[server]\naddr = \"127.0.0.1:{port}\"\n");
    for (kb, model) in [
        ("one", "bge-base-en-v1.5"),
        ("two", "bge-small-en-v1.5"),
        ("three", "bge-small-en-v1.5"),
    ] {
        let corpus = home.join(kb);
        std::fs::create_dir_all(&corpus).unwrap();
        config += &format!(
            "[kb.{kb}]\npath = \"{}\"\nembedding_model = \"{model}\"\n",
            corpus.display()
        );
    }
    let config_path = home.join("kb.toml");
    std::fs::write(&config_path, config).unwrap();
    let stderr_path = home.join("server-stderr.log");
    let child = Command::new(env!("CARGO_BIN_EXE_kb-server"))
        .env("KB_HOME", home)
        .env("KB_EMBEDDER_BIN", &script)
        .env("KB_FAKE_MODEL_LOG", &log)
        .arg("--config")
        .arg(&config_path)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&stderr_path).unwrap())
        .spawn()
        .unwrap();
    let mut server = ServerProc { child, stderr_path };
    let metrics = format!("http://127.0.0.1:{port}/api/metrics");
    let lines = || std::fs::read_to_string(&log).unwrap_or_default();
    poll(&mut server, &metrics, "both models are healthy", |b| {
        b["embedder_degraded"] == false && lines().lines().count() >= 4
    })
    .await;
    assert_eq!(
        lines().lines().collect::<Vec<_>>(),
        [
            "start bge-small-en-v1.5",
            "asked bge-small-en-v1.5",
            "start bge-base-en-v1.5",
            "asked bge-base-en-v1.5",
        ]
    );
}
