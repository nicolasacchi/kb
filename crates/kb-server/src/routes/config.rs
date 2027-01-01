//! `GET /api/config` + `PUT /api/config` — read the daemon's live kb.toml
//! config and write edits back to the file it was loaded from (CE-track).
//!
//! GET returns the running config as JSON plus the resolved source path, a
//! presence map for the share token env vars (names only — never values),
//! and the embedding-model registry for the editor's selects. PUT
//! validates (`kb_core::config::validate`), rejects a changed
//! `[daemon] name` (the state dir + pid file are pinned for the daemon's
//! lifetime), persists comment-preservingly via `save_preserving`, then
//! trips an in-process restart so every field takes effect. A bad edit
//! that won't boot rolls back to last-good in `serve_loop` (CE4).
//!
//! Auth: inherits the `/api/*` `auth_bearer` + `origin_allowlist` layers
//! (loopback bypass), so it's as privileged as `/api/shutdown` — local
//! SPA/CLI need no token; off-loopback needs the bearer + a valid Origin.
//!
//! Most of the config decides who is trusted and what the daemon runs, so
//! it is locked by default. Only the keys in `OPEN_KEYS` may be changed
//! by every admitted caller; any other change must come from a caller the
//! terminal tier admits by identity (`terminal::gate::caller_class_admitted`,
//! judged against the LIVE config). A refused change is a 403
//! (`terminal::gate::config_locked`) before anything is validated,
//! persisted or restarted. `[backup] remote_cmd` is a program, so no caller
//! may change it here at all. PUT is the only code path that accepts a
//! submitted config.
//!
//! The same callers do not get to read the values that are secrets
//! themselves (`secret_values`): GET shows them `HIDDEN` instead. PUT
//! compares their body with exactly that masked view, then puts the live
//! values back, so an echoed body is no change and the placeholder is never
//! written to disk.

use crate::middleware::{error_to_problem_json, Identity};
use crate::state::KbHandles;
use crate::terminal::gate::{caller_class_admitted, config_file_only, config_locked};
use axum::{
    body::Body,
    extract::{Extension, State},
    http::{header, HeaderValue, Response, StatusCode},
    response::IntoResponse,
    Json,
};
use kb_core::config::{KbConfig, ValidationIssue};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// The keys every admitted caller may change; an entry covers everything
/// below it and `*` stands for any one name. Every other key is locked, a
/// key added later included, until it is listed here on purpose. An entry
/// belongs here only if no value of it can widen who is trusted, what is
/// readable, where data goes or what runs.
const OPEN_KEYS: &[&[&str]] = &[
    // Looks.
    &["ui"],
    &["kb", "*", "ui"],
    // Recall and search ranking weights.
    &["memory", "scoring_v2_relevance"],
    &["memory", "scoring_v2_stability"],
    &["memory", "scoring_v2"],
    &["kb", "*", "decay_policy"],
    &["kb", "*", "graph_boost"],
    &["kb", "*", "search"],
    &["kb", "*", "resurface"],
    &["server", "search_ranking"],
    // How long visit history is kept; the API can already purge it.
    &["retention"],
    // Request budgets. They pace callers that are already admitted.
    &["server", "rate_limit"],
    // Indexer pace: when files are looked at, never which ones.
    &["indexer", "debounce_ms"],
    &["indexer", "reconcile_secs"],
    &["indexer", "indexer_nice"],
    &["kb", "*", "reconcile_secs"],
    // Map layout and report targets.
    &["kb", "*", "atlas"],
    &["kb", "*", "slo"],
];

/// Whether the key at `path` is at or below an [`OPEN_KEYS`] entry.
fn is_open<S: AsRef<str>>(path: &[S]) -> bool {
    OPEN_KEYS.iter().any(|open| {
        open.len() <= path.len()
            && open
                .iter()
                .zip(path)
                .all(|(want, have)| *want == "*" || *want == have.as_ref())
    })
}

/// What stands in for a secret value in the config a locked-out caller
/// reads.
const HIDDEN: &str = "(hidden by kb)";

/// Every config value that is a secret itself, in a stable order: the
/// webhook URL (chat services put the credential in it), the uploader's
/// command line and destination (both may carry one), and the redaction
/// patterns (they spell out what is kept from remote readers). `[share]`
/// names environment variables, never their values.
fn secret_values(config: &mut KbConfig) -> Vec<&mut String> {
    let mut out: Vec<&mut String> = Vec::new();
    if let Some(webhooks) = &mut config.webhooks {
        out.push(&mut webhooks.url);
    }
    out.extend(config.backup.remote_cmd.iter_mut().flatten());
    out.extend(config.backup.remote_dest.as_mut());
    for kb in config.kb.values_mut() {
        if let Some(outbound) = &mut kb.outbound {
            out.extend(outbound.redactions.iter_mut().map(|r| &mut r.pattern));
        }
    }
    out
}

/// Replace every secret value with [`HIDDEN`] and return the originals in
/// [`secret_values`] order. An empty value stays empty: it hides nothing,
/// and the reader can tell it is not set.
fn mask_secrets(config: &mut KbConfig) -> Vec<String> {
    secret_values(config)
        .into_iter()
        .map(|slot| {
            if slot.is_empty() {
                String::new()
            } else {
                std::mem::replace(slot, HIDDEN.to_string())
            }
        })
        .collect()
}

/// Whether this caller may read the secret values and change locked keys:
/// the terminal tier's caller rule, under the RUNNING config.
fn may_edit_locked_keys(running: &KbConfig, identity: &Identity) -> bool {
    caller_class_admitted(identity.source, running.terminal.refuse_token_callers())
}

/// The first locked key (dotted path) on which `submitted` differs from
/// `shown`, or `None` when only open keys differ.
fn first_locked_change(shown: &KbConfig, submitted: &KbConfig) -> kb_core::Result<Option<String>> {
    let shown = serde_json::to_value(shown)?;
    let submitted = serde_json::to_value(submitted)?;
    Ok(locked_difference(&mut Vec::new(), &shown, &submitted))
}

/// The walk behind [`first_locked_change`]. A key only one side has (an
/// added or removed corpus) counts as a change of that key; an absent key
/// and `null` are the same thing, an unset option.
fn locked_difference<'a>(
    path: &mut Vec<&'a str>,
    shown: &'a Value,
    submitted: &'a Value,
) -> Option<String> {
    static UNSET: Value = Value::Null;
    if is_open(path) || shown == submitted {
        return None;
    }
    let (Value::Object(a), Value::Object(b)) = (shown, submitted) else {
        return Some(path.join("."));
    };
    for key in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
        path.push(key);
        let found = locked_difference(
            path,
            a.get(key).unwrap_or(&UNSET),
            b.get(key).unwrap_or(&UNSET),
        );
        path.pop();
        if found.is_some() {
            return found;
        }
    }
    None
}

#[derive(Debug, Serialize)]
pub struct ConfigGetResponse {
    /// The running config (what the daemon loaded), as JSON. The share
    /// section holds env-var NAMES only; the values in `secret_values`
    /// read `HIDDEN` for a caller that may not change locked keys.
    pub config: KbConfig,
    /// Resolved path the config was loaded from + that writes go back to.
    pub config_path: String,
    /// Presence (not value) of each configured share token env var, so
    /// the editor can show a "set ✓ / not set" pill without leaking it.
    pub env_present: BTreeMap<String, bool>,
    /// Embedding-model registry names for the per-kb model `<select>`.
    pub embedding_models: Vec<String>,
}

/// Presence map for the share token env vars named in the config. Reports
/// only whether each var is set + non-empty — never the value (mirrors
/// `config::read_secret_env`'s predicate minus the value).
fn env_presence(config: &KbConfig) -> BTreeMap<String, bool> {
    let mut out = BTreeMap::new();
    let mut probe = |name: &str| {
        let present = std::env::var(name)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        out.insert(name.to_string(), present);
    };
    if let Some(cf) = &config.share.cloudflare {
        probe(&cf.api_token_env);
    }
    if let Some(gh) = &config.share.github {
        probe(&gh.token_env);
    }
    out
}

/// GET /api/config — the running config + metadata for the web editor.
/// Secret values are masked for a caller that may not change locked keys.
pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
) -> Json<ConfigGetResponse> {
    let mut config = state.config.read().await.clone();
    if !may_edit_locked_keys(&config, &identity) {
        mask_secrets(&mut config);
    }
    let env_present = env_presence(&config);
    let embedding_models = kb_core::embed::SUPPORTED_MODELS
        .iter()
        .map(|m| m.name.to_string())
        .collect();
    Json(ConfigGetResponse {
        config,
        config_path: state.config_path.display().to_string(),
        env_present,
        embedding_models,
    })
}

#[derive(Debug, Serialize)]
struct IssueJson {
    pointer: String,
    detail: String,
}

impl IssueJson {
    fn from(issue: &ValidationIssue) -> Self {
        Self {
            pointer: issue.pointer.clone(),
            detail: issue.message.clone(),
        }
    }
}

/// Build an RFC7807 problem+json 400 carrying the per-field hard issues in
/// an `errors` array (mirrors `error_to_problem_json`'s shape so the SPA's
/// parser surfaces `detail`, plus field mapping the editor maps back).
fn validation_problem(issues: &[ValidationIssue]) -> Response<Body> {
    let detail = issues
        .iter()
        .filter(|i| i.is_hard())
        .map(|i| format!("{}: {}", i.pointer, i.message))
        .collect::<Vec<_>>()
        .join("; ");
    let errors: Vec<IssueJson> = issues
        .iter()
        .filter(|i| i.is_hard())
        .map(IssueJson::from)
        .collect();
    let err = kb_core::Error::BadRequest(detail.clone());
    let body = serde_json::json!({
        "type": err.problem_type(),
        "title": StatusCode::BAD_REQUEST.canonical_reason().unwrap_or("Bad Request"),
        "status": err.http_status(),
        "detail": detail,
        "errors": errors,
    });
    let mut resp = (StatusCode::BAD_REQUEST, axum::Json(body)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    resp
}

#[derive(Debug, Serialize)]
struct PutResponse {
    restarting: bool,
    config_path: String,
    warnings: Vec<IssueJson>,
}

/// X2 — the embedding dim a kb's boot will ENFORCE under `cfg`: `Some(d)` when
/// a model resolves (`Storage::open` then requires the on-disk dataset to be
/// exactly `d`), `None` when no model resolves (`config_dim = None` → boot
/// trusts whatever dim is on disk, so no clash is possible). Mirrors the boot
/// resolution EXACTLY (`config_dim = resolved_embedding_model(kb)
/// .and_then(model_info).map(dim)` in `lib.rs`); routing through
/// `resolved_embedding_model` gets the per-kb → `[defaults]` → registry-default
/// fallback for free AND honours `disable_embedder_fallback`. The key
/// consequence the old `match` missed: an UNKNOWN model name does NOT resolve to
/// `None` here — it falls through to the registry default (or `[defaults]`), so
/// a typo'd new model whose real dim differs is caught up front instead of
/// failing boot and silently rolling back (deep-review HIGH).
///
/// NB the two call sites are ASYMMETRIC. For the EDITED (new) config this is the
/// enforced dim verbatim. For the RUNNING config, the *disk* dim is what matters,
/// and a fresh dataset was created at `default_model().dim` when no model was
/// enforced — so the running side unwraps `None` to the default at the call
/// site, never here. Collapsing both into one default-bearing helper would skip
/// a genuine clash (new explicit model vs a disk built at the default).
fn enforced_dim(cfg: &KbConfig, kb: &kb_core::config::KbSection) -> Option<i32> {
    cfg.resolved_embedding_model(kb)
        .and_then(kb_core::embed::model_info)
        .map(|i| i.dim as i32)
}

/// PUT /api/config — validate, persist (preserving comments), then trip an
/// in-process restart so every field takes effect. `serve_loop` rolls back
/// to last-good if the new config won't boot. A change outside
/// `OPEN_KEYS` needs a caller the terminal tier admits (403 otherwise).
pub async fn put(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    Json(mut body): Json<KbConfig>,
) -> Response<Body> {
    let running = state.config.read().await.clone();
    let (running_name, running_addr) = (running.daemon.name.clone(), running.server.addr.clone());

    // First, so a refused caller gets the same answer whatever else the
    // body holds.
    let may_edit_locked = may_edit_locked_keys(&running, &identity);
    if may_edit_locked {
        // This caller is never shown the placeholder, so one in its body
        // came from somewhere else and stands for a value it does not know.
        if secret_values(&mut body)
            .iter()
            .any(|value| value.as_str() == HIDDEN)
        {
            return error_to_problem_json(&kb_core::Error::BadRequest(format!(
                "the config holds the text `{HIDDEN}` where a secret value belongs; \
                 reload the settings and save again"
            )));
        }
    } else {
        // Compared with what this caller is shown, not with the live
        // values: a right guess at a secret must read like a wrong one.
        let mut shown = running.clone();
        let hidden = mask_secrets(&mut shown);
        match first_locked_change(&shown, &body) {
            Ok(None) => {}
            Ok(Some(key)) => return config_locked(&key),
            Err(e) => return error_to_problem_json(&e),
        }
        // Every locked key equals the masked view, so the slots line up.
        for (slot, value) in secret_values(&mut body).into_iter().zip(hidden) {
            *slot = value;
        }
    }
    if body.backup.remote_cmd != running.backup.remote_cmd {
        return config_file_only("backup.remote_cmd");
    }

    // The daemon name pins the state dir + pid file for the process's
    // lifetime; an in-process restart can't move them. Reject a change.
    if body.daemon.name != running_name {
        return error_to_problem_json(&kb_core::Error::BadRequest(
            "changing [daemon] name needs a full `kb daemon stop` + restart \
             (the state dir + pid file are pinned to it)"
                .into(),
        ));
    }

    let mut issues = body.validate();
    if !may_edit_locked {
        // A finding on a locked key is about the running config, not this
        // edit, and its text can quote a hidden value.
        for issue in &mut issues {
            if !is_open(&issue.pointer.split('/').skip(1).collect::<Vec<_>>()) {
                issue.message = "the running config has a problem with this setting; \
                                 see `kb config validate` on the daemon's host"
                    .to_string();
            }
        }
    }
    if issues.iter().any(|i| i.is_hard()) {
        return validation_problem(&issues);
    }

    // CE — for a CHANGED bind addr, test-bind it NOW so an unbindable port
    // is rejected before we persist + restart: immediate feedback, and the
    // on-disk config never goes bad (a bad addr that reached disk would
    // strand the daemon on the next OS-level restart). Skip when unchanged
    // — the running daemon already holds the port. The serve_loop rollback
    // (CE4) is the backstop for the residual race between this probe and
    // the restart's real bind.
    if body.server.addr != running_addr {
        if let Err(e) = tokio::net::TcpListener::bind(&body.server.addr).await {
            return error_to_problem_json(&kb_core::Error::BadRequest(format!(
                "cannot bind [server] addr `{}`: {e}",
                body.server.addr
            )));
        }
        // The probe listener drops here, freeing the port for the restart.
    }

    // X2 — reject a dim-incompatible embedding_model change up front. The
    // running daemon booted, so each existing kb's on-disk lance dim equals
    // its current effective-model dim (invariant #4). A changed model (per
    // kb OR via [defaults]) whose dim differs would fail Storage::open at
    // re-boot and silently roll back to the old config — the edit appears to
    // succeed but doesn't take. Catch it here with a clear field error.
    // Skips newly-added kbs (no dataset yet → fresh build at the new dim). An
    // unknown new model is NOT skipped: it resolves to the registry default,
    // whose dim is checked like any other (deep-review HIGH — a typo previously
    // slipped through to a silent boot rollback).
    for (name, new_kb) in &body.kb {
        let Some(old_kb) = running.kb.get(name) else {
            continue; // brand-new kb — fresh, no existing dim to clash with
        };
        // The edited config enforces a dim only when a model resolves; `None`
        // means "no embedder" → boot trusts the disk, so nothing to check.
        if let Some(new_dim) = enforced_dim(&body, new_kb) {
            // The disk dim the running daemon's dataset was built at: its
            // enforced dim, else the default the fresh dataset took when no
            // model was enforced. (Asymmetric on purpose — see `enforced_dim`.)
            let old_dim = enforced_dim(&running, old_kb)
                .unwrap_or(kb_core::embed::default_model().dim as i32);
            if old_dim != new_dim {
                return error_to_problem_json(&kb_core::Error::BadRequest(format!(
                    "kb `{name}`: embedding model resolves to dim {new_dim}, incompatible \
                     with its existing dim {old_dim}. Changing the embedding dimension needs \
                     a re-index (drop + re-add the kb), not a config edit — the daemon would \
                     otherwise reject this at boot and roll back."
                )));
            }
        }
    }

    // Persist to the file the daemon loaded from, preserving comments.
    if let Err(e) = body.save_preserving(&state.config_path) {
        if may_edit_locked {
            return error_to_problem_json(&e);
        }
        // A parse error quotes the offending line of the file.
        tracing::error!(error = %e, "could not write the config file");
        return error_to_problem_json(&kb_core::Error::Config(
            "could not write the config file; see the daemon log".into(),
        ));
    }
    // Reflect the pending change for any GET that races the restart.
    *state.config.write().await = body.clone();

    // Announce BEFORE tripping the watch — the SSE stream closes on
    // shutdown, so an emit after the flip might never flush.
    state.bus.emit(
        "daemon.restarting",
        serde_json::json!({
            "addr": body.server.addr,
            "config_path": state.config_path.display().to_string(),
        }),
    );
    state.restart_requested.store(true, Ordering::SeqCst);
    let _ = state.shutdown.send(true);

    let warnings = issues
        .iter()
        .filter(|i| !i.is_hard())
        .map(IssueJson::from)
        .collect();
    Json(PutResponse {
        restarting: true,
        config_path: state.config_path.display().to_string(),
        warnings,
    })
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::middleware::IdentitySource;

    const BASE_TOML: &str = "[daemon]\nname = \"cfglock\"\n\n\
        [defaults]\ndisable_embedder_fallback = true\n\n\
        # the operator's own note\n[terminal]\nenabled = true\n";

    /// A live state over a real kb.toml in a temp dir.
    fn state_over(toml: &str) -> (tempfile::TempDir, Arc<KbHandles>, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kb.toml");
        std::fs::write(&path, toml).unwrap();
        let cfg = KbConfig::from_toml_str(toml).unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "cfglock"));
        let state = Arc::new(
            KbHandles::new("cfglock".to_string(), paths, chrono::Utc::now())
                .with_config(cfg, path.clone()),
        );
        (tmp, state, path)
    }

    async fn put_as(
        state: &Arc<KbHandles>,
        source: IdentitySource,
        body: KbConfig,
    ) -> Response<Body> {
        put(
            State(state.clone()),
            Extension(Identity {
                user: "u".to_string(),
                source,
            }),
            Json(body),
        )
        .await
    }

    async fn problem_type(resp: Response<Body>) -> String {
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        v["type"].as_str().unwrap_or_default().to_string()
    }

    /// The `[terminal]` keys the lock tests change, one at a time.
    const TERMINAL_KEYS: [&str; 6] = [
        "exec",
        "move_in",
        "browser",
        "refuse_token_callers",
        "enabled",
        "max_terms",
    ];

    /// One edit of the live config's `[terminal]` section.
    fn edit_terminal(c: &mut KbConfig, key: &str) {
        match key {
            "exec" => c.terminal.exec = Some(true),
            "move_in" => c.terminal.move_in = Some(true),
            "browser" => c.terminal.browser = Some(true),
            "refuse_token_callers" => c.terminal.refuse_token_callers = Some(false),
            "enabled" => c.terminal.enabled = Some(false),
            "max_terms" => c.terminal.max_terms = Some(64),
            other => panic!("no edit for `{other}`"),
        }
    }

    #[tokio::test]
    async fn a_token_caller_cannot_change_the_terminal_section() {
        for source in [IdentitySource::Token, IdentitySource::Legacy] {
            for what in TERMINAL_KEYS {
                let (_tmp, state, path) = state_over(BASE_TOML);
                let live = state.config.read().await.clone();
                let mut body = live.clone();
                edit_terminal(&mut body, what);
                // Even alongside an otherwise acceptable edit elsewhere.
                body.indexer.debounce_ms = Some(555);
                let resp = put_as(&state, source, body).await;
                assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{source:?} {what}");
                assert_eq!(
                    resp.headers()
                        .get(header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok()),
                    Some("application/problem+json")
                );
                assert_eq!(
                    problem_type(resp).await,
                    "urn:kb:errors:terminal-config-locked",
                    "{source:?} {what}"
                );
                assert_eq!(
                    std::fs::read(&path).unwrap(),
                    BASE_TOML.as_bytes(),
                    "{source:?} {what}: the file must be byte-identical"
                );
                let after = state.config.read().await.clone();
                assert_eq!(after.terminal, live.terminal, "{source:?} {what}");
                assert_eq!(after.indexer.debounce_ms, live.indexer.debounce_ms);
                assert!(
                    !state.restart_requested.load(Ordering::SeqCst),
                    "{source:?} {what}: a refused write must not restart"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_token_caller_may_still_change_other_sections() {
        for source in [IdentitySource::Token, IdentitySource::Legacy] {
            let (_tmp, state, path) = state_over(BASE_TOML);
            let mut body = state.config.read().await.clone();
            body.indexer.debounce_ms = Some(555);
            let resp = put_as(&state, source, body).await;
            assert_eq!(resp.status(), StatusCode::OK, "{source:?}");
            let written =
                KbConfig::from_toml_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(written.indexer.debounce_ms, Some(555));
            assert_eq!(state.config.read().await.indexer.debounce_ms, Some(555));
            assert!(state.restart_requested.load(Ordering::SeqCst));
        }
    }

    #[tokio::test]
    async fn an_admitted_caller_changes_the_terminal_section_as_before() {
        for source in [IdentitySource::Loopback, IdentitySource::Header] {
            for what in TERMINAL_KEYS {
                let (_tmp, state, path) = state_over(BASE_TOML);
                let mut body = state.config.read().await.clone();
                edit_terminal(&mut body, what);
                let want = body.terminal.clone();
                let resp = put_as(&state, source, body).await;
                assert_eq!(resp.status(), StatusCode::OK, "{source:?} {what}");
                let written =
                    KbConfig::from_toml_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                assert_eq!(written.terminal, want, "{source:?} {what}");
                assert_eq!(state.config.read().await.terminal, want);
            }
        }
    }

    /// The operator opted token callers in (`refuse_token_callers = false`
    /// in the LIVE config), so the tier admits them and they may change it.
    #[tokio::test]
    async fn a_token_caller_may_change_it_once_the_operator_opted_in() {
        let opted_in = format!("{BASE_TOML}refuse_token_callers = false\n");
        for source in [IdentitySource::Token, IdentitySource::Legacy] {
            let (_tmp, state, path) = state_over(&opted_in);
            let mut body = state.config.read().await.clone();
            body.terminal.exec = Some(true);
            let resp = put_as(&state, source, body).await;
            assert_eq!(resp.status(), StatusCode::OK, "{source:?}");
            let written =
                KbConfig::from_toml_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert!(written.terminal.exec());
        }
    }

    /// The `pub` field names of `struct <name>` in kb-core's config source
    /// (the scanner kb-core's own docs-coverage test uses).
    fn pub_fields(name: &str) -> Vec<String> {
        let src = include_str!("../../../kb-core/src/config.rs");
        let head = format!("pub struct {name} {{");
        let start = src
            .find(&head)
            .unwrap_or_else(|| panic!("struct {name} not found in config.rs"));
        let body = &src[start + head.len()..];
        let end = body.find("\n}\n").expect("struct end");
        body[..end]
            .lines()
            .filter_map(|l| l.strip_prefix("    pub "))
            .filter_map(|l| l.split(':').next())
            .map(|f| f.trim().to_string())
            .collect()
    }

    /// Every key of every section that holds an open key: (struct, where it
    /// sits, open keys, locked keys). A key missing from its row fails the
    /// test below, so a new section or key is classified on purpose.
    type Row = (
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
        &'static [&'static str],
    );
    const CLASSIFIED: &[Row] = &[
        (
            "KbConfig",
            &[],
            &["ui", "retention"],
            // `server`, `indexer`, `memory` and `kb` hold open keys too: rows below.
            &[
                "daemon",
                "server",
                "indexer",
                "storage",
                "share",
                "webhooks",
                "defaults",
                "identity",
                "backup",
                "memory",
                "kb",
                "projects",
                "sessions",
                "terminal",
                "dispatch",
                "reader",
                "guest",
                "ebook",
                "host_paths",
            ],
        ),
        (
            "ServerSection",
            &["server"],
            &["rate_limit", "search_ranking"],
            &[
                "addr",
                "mdns",
                "artifact_host_suffix",
                "parent_origin",
                "trusted_proxies",
                "hostnames",
                "attachments",
                "capture",
                "metrics",
                "log_retention_days",
                "fanout_cap",
                "usage_counts",
            ],
        ),
        (
            "IndexerSection",
            &["indexer"],
            &["debounce_ms", "reconcile_secs", "indexer_nice"],
            &["watch_mode", "indexable_extensions"],
        ),
        (
            "KbSection",
            &["kb", "notes"],
            &[
                "ui",
                "graph_boost",
                "atlas",
                "decay_policy",
                "search",
                "reconcile_secs",
                "resurface",
                "slo",
            ],
            &[
                "path",
                "skip_patterns",
                "embedding_model",
                "reranker_model",
                "chunked_embeddings",
                "outbound",
                "templates",
                "memory_scope",
                "project_slugs",
                "default_search_category",
                "code_url",
                "code_repos",
                "versions",
                "git_dir",
                "git_prefix",
                "reading_progress",
                "indexable_extensions",
                "capture_dir",
                "id_patterns",
            ],
        ),
        (
            "UiSection",
            &["ui"],
            &["theme", "accent", "density", "theme_family"],
            &[],
        ),
        (
            "MemorySection",
            &["memory"],
            &["scoring_v2_relevance", "scoring_v2_stability", "scoring_v2"],
            // It can hide every memory, so it does not go with the weights.
            &["min_similarity"],
        ),
        (
            "RetentionSection",
            &["retention"],
            &["history_days", "reading_sections_days"],
            &[],
        ),
        (
            "RateLimitSection",
            &["server", "rate_limit"],
            &["search", "atlas_recompute", "review_post", "history_post"],
            &[],
        ),
        (
            "AtlasSection",
            &["kb", "notes", "atlas"],
            &["k", "layout"],
            &[],
        ),
        (
            "SearchSection",
            &["kb", "notes", "search"],
            &["typo_tolerance"],
            &[],
        ),
        (
            "ResurfaceSection",
            &["kb", "notes", "resurface"],
            &[
                "comment_weight",
                "read_weight",
                "comment_saturation",
                "read_halflife_days",
                "score_floor",
            ],
            &[],
        ),
        (
            "SloSection",
            &["kb", "notes", "slo"],
            &[
                "coderef_resolution_pct",
                "orphan_kb_sessions",
                "ledger_parse_failure_pct",
                "capture_freshness_hours",
                "recall_coverage_pct",
                "recall_coverage_window_days",
            ],
            &[],
        ),
    ];

    #[test]
    fn every_config_key_is_classified_as_open_or_locked() {
        for (name, at, open, locked) in CLASSIFIED {
            let mut have = pub_fields(name);
            let mut want: Vec<String> = open.iter().chain(*locked).map(|k| k.to_string()).collect();
            have.sort();
            want.sort();
            assert_eq!(
                have, want,
                "{name}: a config key is missing from CLASSIFIED (or gone from the struct). \
                 It is locked until OPEN_KEYS lists it; decide, then add it to its row"
            );
            for key in open.iter().chain(*locked) {
                let mut path = at.to_vec();
                path.push(key);
                assert_eq!(is_open(&path), open.contains(key), "{path:?}");
            }
        }
    }

    /// Every section present, so the walk below meets a key of each.
    const FULL_TOML: &str = r#"
[daemon]
name = "cfglock"
[server.rate_limit]
[server.attachments]
[server.capture]
desk_kb = "notes"
[share.cloudflare]
account_id = "a"
team_domain = "t"
[share.github]
owner = "o"
[webhooks]
url = "http://127.0.0.1:9/hook"
types = ["artifact.indexed"]
[backup]
remote_cmd = ["cp", "{src}", "{dest}"]
remote_dest = "/srv/backups"
schedule_hours = 24
remote_timeout_secs = 60
keep_exports = 3
[[identity.users]]
name = "reader"
display = "Reader"
[projects.demo]
roots = ["/srv/demo"]
[host_paths]
"/home/me/notes" = "/srv/notes"
[ebook]
folio_url = "https://folio.example.com"
folio_token_file = "/etc/kb/folio-token"
[terminal.files]
kb = "notes"
browse_roots = ["/srv/shared"]
federated = true
[kb.notes]
path = "/srv/notes"
[kb.notes.outbound]
redactions = [{ pattern = "p", replacement = "r" }]
[kb.notes.atlas]
[kb.notes.resurface]
[kb.notes.slo]
"#;

    fn leaves(path: &mut Vec<String>, value: &Value, out: &mut Vec<Vec<String>>) {
        match value {
            Value::Object(map) if !map.is_empty() => {
                for (key, child) in map {
                    path.push(key.clone());
                    leaves(path, child, out);
                    path.pop();
                }
            }
            _ => out.push(path.clone()),
        }
    }

    #[test]
    fn a_change_is_reported_unless_its_key_is_open() {
        let live = serde_json::to_value(KbConfig::from_toml_str(FULL_TOML).unwrap()).unwrap();
        for key in pub_fields("KbConfig") {
            assert!(!live[&key].is_null(), "FULL_TOML lacks [{key}]");
        }
        assert_eq!(locked_difference(&mut Vec::new(), &live, &live), None);
        let mut all = Vec::new();
        leaves(&mut Vec::new(), &live, &mut all);
        let mut open = 0;
        for leaf in &all {
            let mut changed = live.clone();
            // A key of `[host_paths]` is a path, and a pointer escapes its `/`.
            let pointer: String = leaf
                .iter()
                .map(|key| format!("/{}", key.replace('~', "~0").replace('/', "~1")))
                .collect();
            *changed.pointer_mut(&pointer).unwrap() = Value::from("changed");
            let found = locked_difference(&mut Vec::new(), &live, &changed);
            if is_open(leaf) {
                open += 1;
                assert_eq!(found, None, "{leaf:?}");
            } else {
                assert_eq!(found, Some(leaf.join(".")), "{leaf:?}");
            }
        }
        assert!(open > 0 && open < all.len());
    }

    #[test]
    fn adding_or_removing_a_corpus_is_a_locked_change() {
        let one = KbConfig::from_toml_str("[kb.a]\npath = \"/srv/a\"\n").unwrap();
        let two = KbConfig::from_toml_str("[kb.a]\npath = \"/srv/a\"\n[kb.b]\npath = \"/srv/b\"\n")
            .unwrap();
        for (from, to) in [(&one, &two), (&two, &one)] {
            assert_eq!(
                first_locked_change(from, to).unwrap().as_deref(),
                Some("kb.b")
            );
        }
        // A corpus called like an open key does not open its settings.
        let ui = KbConfig::from_toml_str("[kb.ui]\npath = \"/srv/a\"\n").unwrap();
        let moved = KbConfig::from_toml_str("[kb.ui]\npath = \"/srv/b\"\n").unwrap();
        assert_eq!(
            first_locked_change(&ui, &moved).unwrap().as_deref(),
            Some("kb.ui.path")
        );
    }

    /// A config with one of each secret value, on top of [`BASE_TOML`].
    fn secrets_toml() -> String {
        format!(
            "{BASE_TOML}\n[webhooks]\nurl = \"http://127.0.0.1:9/hook-secret\"\n\n\
             [backup]\nremote_cmd = [\"cp\", \"--key=cmd-secret\", \"{{src}}\"]\n\
             remote_dest = \"remote:dest-secret\"\n\n\
             [kb.notes]\npath = \"/srv/notes\"\n\n[kb.notes.outbound]\n\
             redactions = [{{ pattern = \"codename-secret\", replacement = \"x\" }}]\n"
        )
    }

    async fn get_as(state: &Arc<KbHandles>, source: IdentitySource) -> KbConfig {
        get(
            State(state.clone()),
            Extension(Identity {
                user: "u".to_string(),
                source,
            }),
        )
        .await
        .0
        .config
    }

    #[tokio::test]
    async fn secrets_are_hidden_from_a_caller_that_may_not_change_them() {
        let (_tmp, state, _path) = state_over(&secrets_toml());
        for source in [IdentitySource::Token, IdentitySource::Legacy] {
            let seen = get_as(&state, source).await;
            assert!(
                !serde_json::to_string(&seen).unwrap().contains("secret"),
                "{source:?}"
            );
            assert_eq!(seen.webhooks.unwrap().url, HIDDEN);
            assert_eq!(seen.backup.remote_cmd.unwrap(), [HIDDEN; 3]);
            assert_eq!(seen.backup.remote_dest.as_deref(), Some(HIDDEN));
        }
        for source in [IdentitySource::Loopback, IdentitySource::Header] {
            let seen = serde_json::to_string(&get_as(&state, source).await).unwrap();
            for secret in [
                "hook-secret",
                "cmd-secret",
                "dest-secret",
                "codename-secret",
            ] {
                assert!(seen.contains(secret), "{source:?} {secret}");
            }
        }
    }

    #[tokio::test]
    async fn an_echoed_masked_config_is_no_change_and_keeps_the_secrets() {
        let toml = secrets_toml();
        let (_tmp, state, path) = state_over(&toml);
        let mut body = get_as(&state, IdentitySource::Token).await;
        body.ui.theme = Some("ink".to_string());
        let resp = put_as(&state, IdentitySource::Token, body).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(HIDDEN), "{text}");
        let mut written = KbConfig::from_toml_str(&text).unwrap();
        assert_eq!(written.ui.theme.as_deref(), Some("ink"));
        let mut before = KbConfig::from_toml_str(&toml).unwrap();
        assert_eq!(first_locked_change(&before, &written).unwrap(), None);
        assert_eq!(mask_secrets(&mut written), mask_secrets(&mut before));
        assert_eq!(
            mask_secrets(&mut state.config.read().await.clone()).len(),
            6,
            "webhook url, three argv entries, destination, one pattern"
        );
    }

    /// The live value and any other value get the same answer, so the
    /// refusal does not confirm a guess.
    #[tokio::test]
    async fn a_right_guess_at_a_secret_is_refused_like_a_wrong_one() {
        for guess in ["http://127.0.0.1:9/hook-secret", "http://127.0.0.1:9/no"] {
            let toml = secrets_toml();
            let (_tmp, state, path) = state_over(&toml);
            let mut body = get_as(&state, IdentitySource::Token).await;
            body.webhooks.as_mut().unwrap().url = guess.to_string();
            let resp = put_as(&state, IdentitySource::Token, body).await;
            assert_eq!(resp.status(), StatusCode::FORBIDDEN);
            assert_eq!(problem_type(resp).await, "urn:kb:errors:config-locked");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), toml);
        }
    }

    #[tokio::test]
    async fn the_placeholder_is_never_saved_as_a_value() {
        let toml = secrets_toml();
        let (_tmp, state, path) = state_over(&toml);
        let masked = get_as(&state, IdentitySource::Token).await;
        let resp = put_as(&state, IdentitySource::Loopback, masked).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), toml);
    }

    #[tokio::test]
    async fn the_uploader_command_is_changed_in_the_file_only() {
        let toml = secrets_toml();
        for source in [
            IdentitySource::Loopback,
            IdentitySource::Header,
            IdentitySource::Token,
            IdentitySource::Legacy,
        ] {
            for cmd in [None, Some(vec!["sh".to_string(), "-c".to_string()])] {
                let (_tmp, state, path) = state_over(&toml);
                let mut body = get_as(&state, source).await;
                body.backup.remote_cmd = cmd;
                let resp = put_as(&state, source, body).await;
                assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{source:?}");
                assert_eq!(problem_type(resp).await, "urn:kb:errors:config-locked");
                assert_eq!(std::fs::read_to_string(&path).unwrap(), toml);
                assert!(!state.restart_requested.load(Ordering::SeqCst));
            }
        }
    }

    /// Validation quotes a bad URL in its message. A caller that is not
    /// shown the URL must not read it there either.
    #[tokio::test]
    async fn a_validation_message_does_not_quote_a_hidden_value() {
        let toml =
            format!("{BASE_TOML}\n[webhooks]\nurl = \"ftp://files.example.com/url-secret\"\n");
        for (source, quoted) in [
            (IdentitySource::Token, false),
            (IdentitySource::Loopback, true),
        ] {
            let (_tmp, state, _path) = state_over(&toml);
            let mut body = get_as(&state, source).await;
            body.indexer.debounce_ms = Some(555);
            let resp = put_as(&state, source, body).await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{source:?}");
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap();
            let text = String::from_utf8(bytes.to_vec()).unwrap();
            assert!(text.contains("/webhooks/url"), "{text}");
            assert_eq!(text.contains("url-secret"), quoted, "{text}");
        }
    }

    /// What the web editor does: GET the config as JSON, send it back. With
    /// `[terminal]` untouched that round trip must compare equal, or every
    /// save by a token caller would be refused.
    #[tokio::test]
    async fn a_json_round_trip_of_the_live_config_is_not_a_terminal_change() {
        let echo = |live: &KbConfig| -> KbConfig {
            serde_json::from_value(serde_json::to_value(live).unwrap()).unwrap()
        };
        // Every optional shape of the section survives the round trip.
        let shapes = [
            String::new(),
            format!("{BASE_TOML}max_terms = 3\nexec = false\n"),
            format!("{BASE_TOML}\n[terminal.files]\n"),
            format!("{BASE_TOML}\n[terminal.files]\nkb = \"files\"\nfederated = true\n"),
            format!("{BASE_TOML}\n[terminal.files]\nbrowse_roots = [\"/srv/shared\"]\n"),
        ];
        for toml in &shapes {
            let live = KbConfig::from_toml_str(toml).unwrap();
            assert_eq!(echo(&live).terminal, live.terminal, "{toml}");
        }
        let (_tmp, state, _path) = state_over(BASE_TOML);
        let live: KbConfig = state.config.read().await.clone();
        let echoed = echo(&live);
        let resp = put_as(&state, IdentitySource::Token, echoed).await;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    fn kb_with_model(model: Option<&str>) -> kb_core::config::KbSection {
        // KbSection has no Default; build via serde so every #[serde(default)]
        // field is filled and we only set `path` + `embedding_model`.
        serde_json::from_value(serde_json::json!({
            "path": "/tmp/x",
            "embedding_model": model,
        }))
        .unwrap()
    }

    // deep-review HIGH — the old `match` returned `None` for an unknown model
    // name (check skipped), but boot resolves an unknown name THROUGH to the
    // registry default, so a typo whose default dim differs from the disk would
    // slip past the guard and fail boot, silently rolling back. `enforced_dim`
    // must match boot: unknown → Some(registry-default dim), never None.
    #[test]
    fn enforced_dim_resolves_unknown_model_to_registry_default_not_none() {
        let cfg = KbConfig::default(); // defaults: no model, fallback enabled
        let default_dim = kb_core::embed::default_model().dim as i32;

        // Unknown name → registry default dim (the bug fix), NOT None.
        assert_eq!(
            enforced_dim(&cfg, &kb_with_model(Some("bge-totally-bogus"))),
            Some(default_dim),
        );
        // A known 768 model still resolves to 768.
        assert_eq!(
            enforced_dim(&cfg, &kb_with_model(Some("bge-base-en-v1.5"))),
            Some(768),
        );
        // No model + fallback enabled → registry default (the disk dim a fresh
        // dataset was built at).
        assert_eq!(enforced_dim(&cfg, &kb_with_model(None)), Some(default_dim));
    }

    // With `disable_embedder_fallback`, no resolvable model → None ("no embedder
    // enforced"), so the new (edited) side of the check is skipped — boot trusts
    // the disk dim, so there is nothing to clash with.
    #[test]
    fn enforced_dim_none_when_no_model_and_fallback_disabled() {
        let mut cfg = KbConfig::default();
        cfg.defaults.disable_embedder_fallback = true;
        assert_eq!(enforced_dim(&cfg, &kb_with_model(None)), None);
        // An unknown name with fallback disabled also resolves to nothing.
        assert_eq!(enforced_dim(&cfg, &kb_with_model(Some("bge-bogus"))), None,);
    }
}
