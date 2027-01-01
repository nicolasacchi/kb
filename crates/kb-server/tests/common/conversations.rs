//! A daemon with terminals over one corpus of captured conversations, for the
//! two doors of the search in them (`terms_search_past.rs`, `sessions_find.rs`).
//! Every transcript is synthetic.

use super::fake_runner::{spawn_fake, Fake};
use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, SessionsSection, TerminalSection,
    UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;

pub const FIXTURE_TOKEN: &str = "test-token-fixture-deadbeef";
pub const KB: &str = "conversations";
pub const KEY: &str = concat!("AKIA", "ABCDEFGHIJKLMNOP");

fn section(path: std::path::PathBuf) -> KbSection {
    KbSection {
        path,
        skip_patterns: Vec::new(),
        ui: UiSection::default(),
        embedding_model: None,
        reranker_model: None,
        chunked_embeddings: false,
        graph_boost: None,
        outbound: None,
        atlas: None,
        templates: BTreeMap::new(),
        memory_scope: Some("global".into()),
        project_slugs: Vec::new(),
        default_search_category: None,
        code_url: None,
        code_repos: Default::default(),
        decay_policy: None,
        versions: None,
        git_dir: None,
        git_prefix: None,
        reading_progress: None,
        search: Default::default(),
        indexable_extensions: None,
        reconcile_secs: None,
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    }
}

pub struct Daemon {
    pub fake: Fake,
    pub addr: SocketAddr,
    /// The index of all that was said, where it is kept.
    pub said: std::path::PathBuf,
    /// The folder of the captures.
    pub source: std::path::PathBuf,
    _tmp: tempfile::TempDir,
}

/// A daemon over one corpus of `files`, with every one of `sessions` known.
pub async fn boot(files: &[(String, String)], sessions: &[&str]) -> Daemon {
    boot_with(files, sessions, SessionsSection::default()).await
}

/// [`boot`] with a `[sessions]` of its own.
pub async fn boot_with(
    files: &[(String, String)],
    sessions: &[&str],
    section_of_sessions: SessionsSection,
) -> Daemon {
    let fake = spawn_fake();
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join(KB);
    std::fs::create_dir_all(&source).unwrap();
    for (name, html) in files {
        std::fs::write(source.join(name), html).unwrap();
    }
    let daemon_name = format!("past-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb.insert(KbName::new(KB).unwrap(), section(source.clone()));
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        kb,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        terminal: TerminalSection {
            enabled: Some(true),
            runner_socket: Some(fake.socket.clone()),
            ..Default::default()
        },
        sessions: section_of_sessions,
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let said = paths.kb_said_file(&KbName::new(KB).unwrap());
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    super::wait_http_up(addr).await;
    super::wait_docs_listed(addr, KB, files.len()).await;
    for sid in sessions {
        super::poll_until("the session rows to land", || async move {
            let url = format!("http://{addr}/api/sessions/{sid}");
            let resp = reqwest::get(url).await.ok()?;
            resp.status().is_success().then_some(())
        })
        .await;
    }
    Daemon {
        fake,
        _tmp: tmp,
        addr,
        said,
        source,
    }
}

/// `GET path` as JSON.
pub async fn get(addr: SocketAddr, path: &str) -> Value {
    let url = format!("http://{addr}{path}");
    reqwest::get(url).await.unwrap().json().await.unwrap()
}

pub fn uuid(n: u32) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}

pub fn turn_id(n: u32) -> String {
    kb_core::sessions::view::turn_id_from_uuid(&uuid(n))
}

/// A prompt of `sid` that somebody typed at `hour`:00.
pub fn prompt(sid: &str, n: u32, hour: u32, text: &str) -> Value {
    json!({
        "type": "user", "sessionId": sid, "promptSource": "typed", "uuid": uuid(n),
        "cwd": "/work/proj", "timestamp": format!("2026-06-01T{hour:02}:00:00Z"),
        "message": {"role": "user", "content": text},
    })
}

/// A capture taken at `hour`:00, as `(file name, html)`.
pub fn capture(sid: &str, hour: u32, records: &[Value]) -> (String, String) {
    let jsonl: String = records.iter().map(|r| format!("{r}\n")).collect();
    let escaped = jsonl
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Session transcript {sid}</title>\
         <meta name=\"kb-category\" content=\"memory-session\">\
         <meta name=\"kb-session\" content=\"{sid}\"></head><body>\
         <h1>Session transcript {sid}</h1><pre>{escaped}</pre></body></html>"
    );
    (format!("session-20260601T{hour:02}0000Z-{sid}.html"), html)
}
