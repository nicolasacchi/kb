//! `GET`/`PUT /api/config` over the REAL router: which caller may change
//! which key, which caller may read the secret values, and what is on disk
//! after a refusal or a failed restart. Every value is synthetic.

mod common;

use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::PathBuf;

const FIXTURE_TOKEN: &str = "test-token-fixture-deadbeef";
const HOOK: &str = "http://127.0.0.1:9/hook-secret";
const DEST: &str = "remote:dest-secret";
const PATTERN: &str = "codename-secret";

struct Daemon {
    _tmp: tempfile::TempDir,
    addr: SocketAddr,
    file: PathBuf,
}

/// A daemon over a kb.toml that holds one of each secret value, with the
/// shared token configured. A request from this process is a loopback
/// caller without the token and a token caller with it.
async fn boot() -> Daemon {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let text = format!(
        "# the operator's own note\n[daemon]\nname = \"cfg-lock\"\n\n\
         [defaults]\ndisable_embedder_fallback = true\n\n\
         [webhooks]\nurl = \"{HOOK}\"\n\n\
         [backup]\nremote_cmd = [\"cp\", \"--key=cmd-secret\", \"{{src}}\"]\n\
         remote_dest = \"{DEST}\"\n\n\
         [kb.smoke]\npath = \"{}\"\n\n\
         [kb.smoke.outbound]\n\
         redactions = [{{ pattern = \"{PATTERN}\", replacement = \"x\" }}]\n",
        source.display()
    );
    let cfg = KbConfig::from_toml_str(&text).unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "cfg-lock");
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    let file = paths.config_file();
    std::fs::write(&file, &text).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    Daemon {
        _tmp: tmp,
        addr,
        file,
    }
}

async fn get_config(addr: SocketAddr, token: bool) -> Value {
    let mut req = reqwest::Client::new().get(format!("http://{addr}/api/config"));
    if token {
        req = req.header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
    }
    let resp = req.send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let mut body: Value = resp.json().await.unwrap();
    body["config"].take()
}

async fn put_config(addr: SocketAddr, token: bool, config: &Value) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .put(format!("http://{addr}/api/config"))
        .json(config);
    if token {
        req = req.header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
    }
    let resp = req.send().await.unwrap();
    let status = resp.status().as_u16();
    (status, resp.json().await.unwrap())
}

/// Set the value at a dotted key.
fn set(config: &mut Value, key: &str, value: Value) {
    let mut at = config;
    for part in key.split('.') {
        at = &mut at[part];
    }
    *at = value;
}

fn get<'a>(config: &'a Value, key: &str) -> &'a Value {
    key.split('.').fold(config, |at, part| &at[part])
}

#[tokio::test]
async fn a_token_caller_cannot_change_a_key_that_moves_a_boundary() {
    let d = boot().await;
    let before = std::fs::read(&d.file).unwrap();
    let base = get_config(d.addr, true).await;
    let mut edits: Vec<(&str, Value)> = vec![
        ("backup.remote_cmd", json!(["sh", "-c", "id"])),
        ("backup.remote_dest", json!("elsewhere:x")),
        ("backup.schedule_hours", json!(1)),
        ("server.trusted_proxies", json!(["203.0.113.9"])),
        ("identity.header", json!("X-Any")),
        ("identity.operator", json!("mallory")),
        ("server.addr", json!("0.0.0.0:4999")),
        ("server.hostnames", json!(["evil.example"])),
        ("server.parent_origin", json!("https://evil.example")),
        ("server.artifact_host_suffix", json!(".evil.example")),
        ("kb.smoke.path", json!("/")),
        ("kb.smoke.git_dir", json!("/")),
        ("kb.smoke.indexable_extensions", json!({"json": "markdown"})),
        ("kb.smoke.capture_dir", json!("elsewhere")),
        ("kb.smoke.memory_scope", json!("global")),
        ("kb.smoke.outbound", Value::Null),
        ("kb.extra", json!({"path": "/"})),
        ("reader.corpora", json!(["smoke"])),
        ("reader.tokens_dir", json!("/srv/elsewhere")),
        ("guest.corpora", json!(["smoke"])),
        ("guest.tokens_dir", json!("/srv/elsewhere")),
        ("sessions.live_transcripts_dir", json!("/")),
        ("webhooks.url", json!("https://evil.example/hook")),
        ("webhooks.types", json!(["artifact.indexed"])),
        (
            "share.cloudflare",
            json!({"account_id": "a", "team_domain": "t", "api_token_env": "HOME"}),
        ),
        ("share.github", json!({"owner": "o", "token_env": "HOME"})),
        ("projects.extra", json!({"roots": ["/"]})),
    ];
    // Switches, each turned to what it is not.
    for key in [
        "reader.enabled",
        "reader.unsafe_allow_personal_corpora",
        "guest.enabled",
        "guest.refuse_token_callers",
        "guest.drops",
        "dispatch.enabled",
        "dispatch.permission_hook",
        "dispatch.keys_fallback",
        "dispatch.ask_hook",
        "webhooks.allow_private",
        "terminal.enabled",
        "terminal.refuse_token_callers",
    ] {
        let on = get(&base, key).as_bool().unwrap_or(false);
        edits.push((key, json!(!on)));
    }
    for (key, value) in edits {
        let mut config = base.clone();
        set(&mut config, key, value);
        // An open key beside it does not carry the change through.
        set(&mut config, "ui.theme", json!("ink"));
        let (status, body) = put_config(d.addr, true, &config).await;
        assert_eq!(status, 403, "{key}: {body}");
        let urn = if key.starts_with("terminal.") {
            "urn:kb:errors:terminal-config-locked"
        } else {
            "urn:kb:errors:config-locked"
        };
        assert_eq!(body["type"], urn, "{key}");
        let detail = body["detail"].as_str().unwrap_or_default();
        assert!(detail.contains(&format!("`{key}`")), "{key}: {detail}");
        assert_eq!(std::fs::read(&d.file).unwrap(), before, "{key}");
    }
    assert_eq!(get_config(d.addr, true).await, base);
}

#[tokio::test]
async fn a_token_caller_changes_an_open_key_and_the_locked_ones_stay() {
    let d = boot().await;
    let before = std::fs::read_to_string(&d.file).unwrap();
    let mut config = get_config(d.addr, true).await;
    set(&mut config, "ui.theme", json!("ink"));
    set(&mut config, "memory.scoring_v2_stability", json!(true));
    set(&mut config, "kb.smoke.decay_policy", json!("strict"));
    let (status, body) = put_config(d.addr, true, &config).await;
    assert_eq!(status, 200, "{body}");
    let text = std::fs::read_to_string(&d.file).unwrap();
    assert!(text.contains("# the operator's own note"), "{text}");
    let written = KbConfig::from_toml_str(&text).unwrap();
    let mut want = KbConfig::from_toml_str(&before).unwrap();
    want.ui.theme = Some("ink".to_string());
    want.memory.scoring_v2_stability = true;
    want.kb
        .get_mut(&KbName::new("smoke").unwrap())
        .unwrap()
        .decay_policy = Some("strict".to_string());
    assert_eq!(
        serde_json::to_value(&written).unwrap(),
        serde_json::to_value(&want).unwrap()
    );
}

#[tokio::test]
async fn a_loopback_caller_changes_both() {
    let d = boot().await;
    let mut config = get_config(d.addr, false).await;
    set(&mut config, "ui.theme", json!("ink"));
    set(&mut config, "server.hostnames", json!(["kb.example.com"]));
    let (status, body) = put_config(d.addr, false, &config).await;
    assert_eq!(status, 200, "{body}");
    let written = KbConfig::load(&d.file).unwrap();
    assert_eq!(written.ui.theme.as_deref(), Some("ink"));
    assert_eq!(written.server.hostnames, ["kb.example.com"]);
    assert_eq!(written.webhooks.unwrap().url, HOOK);
}

#[tokio::test]
async fn no_caller_changes_the_uploader_command() {
    let d = boot().await;
    let before = std::fs::read(&d.file).unwrap();
    for token in [false, true] {
        let mut config = get_config(d.addr, token).await;
        set(&mut config, "backup.remote_cmd", json!(["sh", "-c", "id"]));
        let (status, body) = put_config(d.addr, token, &config).await;
        assert_eq!(status, 403, "{body}");
        assert_eq!(body["type"], "urn:kb:errors:config-locked");
        let detail = body["detail"].as_str().unwrap_or_default();
        assert!(
            detail.contains("`backup.remote_cmd`") && detail.contains("kb.toml"),
            "{detail}"
        );
        assert_eq!(std::fs::read(&d.file).unwrap(), before);
    }
}

#[tokio::test]
async fn the_secret_values_are_masked_for_a_token_caller_only() {
    let d = boot().await;
    let masked = get_config(d.addr, true).await;
    let text = masked.to_string();
    for secret in ["hook-secret", "cmd-secret", "dest-secret", PATTERN] {
        assert!(!text.contains(secret), "{secret}");
    }
    let plain = get_config(d.addr, false).await;
    assert_eq!(plain["webhooks"]["url"], HOOK);
    assert_eq!(plain["backup"]["remote_cmd"][1], "--key=cmd-secret");
    assert_eq!(plain["backup"]["remote_dest"], DEST);
    assert_eq!(
        plain["kb"]["smoke"]["outbound"]["redactions"][0]["pattern"],
        PATTERN
    );
    // Everything else reads the same.
    let mut same = masked.clone();
    for key in ["webhooks.url", "backup.remote_cmd", "backup.remote_dest"] {
        set(&mut same, key, get(&plain, key).clone());
    }
    same["kb"]["smoke"]["outbound"]["redactions"][0]["pattern"] = json!(PATTERN);
    assert_eq!(same, plain);
}

#[tokio::test]
async fn a_masked_config_sent_back_unchanged_is_no_change() {
    let d = boot().await;
    let before = std::fs::read(&d.file).unwrap();
    let config = get_config(d.addr, true).await;
    let (status, body) = put_config(d.addr, true, &config).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(std::fs::read(&d.file).unwrap(), before);
}

/// The save passes every check at PUT time and fails at boot: a NEW corpus
/// whose dataset on disk has another embedding size than the model it asks
/// for (only corpora that already run are checked at PUT time). The daemon
/// comes back on the old config, and so does the file, its comments and
/// permissions included.
#[tokio::test]
async fn a_failed_restart_puts_the_previous_file_back() {
    use kb_core::storage::lance::Storage;
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    let broken = tmp.path().join("broken");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&broken).unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), "cfg-rollback");
    drop(
        Storage::open(&paths.kb_lance(&KbName::new("broken").unwrap()), Some(384))
            .await
            .unwrap(),
    );
    let port = common::free_port();
    let file = tmp.path().join("kb.toml");
    let before = format!(
        "# the operator's own note\n[daemon]\nname = \"cfg-rollback\"\n\n\
         [server]\naddr = \"127.0.0.1:{port}\"\n\n\
         [defaults]\ndisable_embedder_fallback = true\n\n\
         [kb.smoke]\npath = \"{}\"\n",
        source.display()
    );
    std::fs::write(&file, &before).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();

    let config_path = file.clone();
    let daemon = tokio::spawn(async move { kb_server::serve_loop(config_path, paths).await });
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    common::wait_http_up(addr).await;
    let first = started_at(addr).await.expect("identity answers");

    let mut config = get_config(addr, false).await;
    set(
        &mut config,
        "kb.broken",
        json!({"path": broken, "embedding_model": "bge-base-en-v1.5"}),
    );
    let (status, body) = put_config(addr, false, &config).await;
    assert_eq!(status, 200, "{body}");

    common::poll_until("the daemon to come back after the rollback", || {
        let first = first.clone();
        async move { started_at(addr).await.filter(|now| *now != first) }
    })
    .await;
    assert!(get_config(addr, false).await["kb"]["broken"].is_null());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    daemon.abort();
}

async fn started_at(addr: SocketAddr) -> Option<String> {
    let resp = reqwest::get(format!("http://{addr}/api/identity"))
        .await
        .ok()?;
    let body: Value = resp.json().await.ok()?;
    body["started_at"].as_str().map(str::to_string)
}
