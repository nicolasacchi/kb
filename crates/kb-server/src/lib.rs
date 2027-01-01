//! kb-server — axum HTTP+SSE daemon. `serve_with_paths` builds the router,
//! spawns one storage actor + one watcher + one indexer per kb, binds the
//! listener, and runs `axum::serve(...).await`, returning a `ServeOutcome`.
//!
//! `serve_loop` wraps it in the boot loop that re-reads the config + rebuilds
//! on a `PUT /api/config` restart (rolling back to last-good on a failed
//! boot). kb-cli's `kb daemon` subcommand + the standalone `kb-server` binary
//! both call `serve_loop`; `serve(config)` is a single-shot convenience.

pub mod books;
pub mod client_errors;
pub mod dispatch_delivery;
pub mod dispatch_keys;
pub mod dispatch_rules;
pub mod dispatch_slash;
pub mod embed_cache;
pub mod guest_runtime;
pub mod live_asks;
pub mod live_registry;
pub mod live_tail_cache;
pub mod mdns;
pub mod middleware;
pub mod precompressed;
pub mod replay_cache;
pub mod router;
pub mod routes;
mod said;
pub mod scrub;
pub mod session_links;
pub mod session_names;
pub mod slate_registry;
pub mod state;
pub mod terminal;
#[cfg(test)]
mod test_log;
pub mod touches_cache;
pub mod touches_scan;
pub mod usage_counts;
pub mod web_files;

use anyhow::{Context, Result};
use axum::serve::{ListenerExt, TapIo};
use kb_core::{
    config::KbConfig,
    embed::{models_cache_dir, Embedder},
    events::EventBus,
    paths::KbPaths,
    storage::StorageActor,
    types::KbName,
    watcher::{Watcher, WatcherConfig},
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

pub use router::build_router;
pub use state::{KbContext, KbHandles};

/// PF-B1 — process-wide build stamp, injected by the launching BIN.
///
/// The git probe lives in the leaf `kb-buildstamp` crate (the only
/// build.rs watching `.git/HEAD`), so this lib no longer recompiles on
/// every commit — and cargo cannot scope a dependency to one target of a
/// package, so the stamp must arrive at runtime rather than via a
/// bin-only dep. `kb daemon` (kb-cli) injects the real probe values; the
/// standalone `kb-server` bin stamps from plain `option_env!`. Unset
/// (tests, embedded consumers) the identity route serves the same
/// `0.0.0-dev`/`unknown` fallbacks the old build.rs produced absent git —
/// `"unknown"` is the value the SPA drift guard no-ops on by contract.
#[derive(Debug, Clone, Copy)]
pub struct BuildStamp {
    pub version: &'static str,
    pub build_sha: &'static str,
}

static BUILD_STAMP: std::sync::OnceLock<BuildStamp> = std::sync::OnceLock::new();

/// Install the process-wide build stamp. First caller wins; later calls
/// are ignored so an in-process config restart can't flip it mid-flight.
pub fn set_build_stamp(version: &'static str, build_sha: &'static str) {
    let _ = BUILD_STAMP.set(BuildStamp { version, build_sha });
}

pub(crate) fn build_stamp() -> BuildStamp {
    BUILD_STAMP.get().copied().unwrap_or(BuildStamp {
        version: "0.0.0-dev",
        build_sha: "unknown",
    })
}

/// Run the daemon to completion (or until the process is signalled).
///
/// Steps:
/// 1. Resolve XDG paths for the daemon name.
/// 2. For each kb in the config: open storage, start watcher + indexer.
/// 3. Build the axum router with all 9 v0.0.1 routes + virtual-host
///    dispatch for the `<id>.artifacts.localhost` subdomain.
/// 4. Bind the listener (default `127.0.0.1:4000`) and serve.
pub async fn serve(config: KbConfig) -> Result<()> {
    let paths = build_xdg_paths(&config)?;
    // Single-shot (no restart loop): for callers that hand us an
    // already-parsed config without a source path. Web edits go through
    // `serve_loop`, which owns the config path + reload cycle.
    let config_path = paths.config_file();
    serve_with_paths(config, config_path, paths)
        .await
        .map(|_| ())
}

/// CE — how one `serve_with_paths` run ended: the process should exit
/// (`Shutdown` — OS signal or `/api/shutdown`) or the daemon should
/// rebuild from a freshly-read config (`Restart` — `PUT /api/config`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServeOutcome {
    Restart,
    Shutdown,
}

/// CE — the daemon boot loop. Serve; on a config-PUT restart, re-read the
/// config from `config_path` + rebuild, rolling back to the last-known-
/// good config if the new one fails to boot (e.g. an unbindable addr) so
/// a bad edit can't strand the daemon. The rollback covers the file too: a
/// rejected config left there would be loaded, and fail, at the next real
/// start. `paths` is pinned for the loop's
/// lifetime — the pid file + state dir derive from the daemon name, which
/// `PUT /api/config` refuses to change. Both `kb daemon` and the
/// standalone binary call this.
pub async fn serve_loop(config_path: std::path::PathBuf, paths: KbPaths) -> Result<()> {
    let mut current = load_config_for_serve(&config_path);
    let mut last_good: Option<LoadedConfig> = None;
    loop {
        match serve_with_paths(current.config.clone(), config_path.clone(), paths.clone()).await {
            Ok(ServeOutcome::Shutdown) => return Ok(()),
            Ok(ServeOutcome::Restart) => {
                // `current` served successfully → it's the new last-good.
                last_good = Some(current.clone());
                // Re-read the edited file. If it's gone bad since the PUT
                // (parse error or a hard validation issue from external
                // tampering), keep serving last-good rather than booting
                // a broken config.
                current = match LoadedConfig::read(&config_path) {
                    Ok(next) if next.config.validate().iter().all(|i| !i.is_hard()) => {
                        tracing::info!("config changed; restarting daemon in-process");
                        next
                    }
                    Ok(_) => {
                        tracing::error!(
                            "reloaded config has hard validation errors; keeping last-good"
                        );
                        last_good.clone().expect("just set")
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "reloaded config failed to parse; keeping last-good");
                        last_good.clone().expect("just set")
                    }
                };
            }
            Err(e) => {
                // `current` failed to bind/boot. Roll back to a *different*
                // last-good; otherwise (first boot, or last-good itself
                // broken) the failure is fatal.
                match &last_good {
                    Some(good) if !configs_equal(&good.config, &current.config) => {
                        tracing::error!(error = %e, "restart failed to boot; rolling back to last-good config");
                        restore_config_file(&config_path, &current, good);
                        current = good.clone();
                    }
                    _ => return Err(e),
                }
            }
        }
    }
}

/// A config together with the file it was read from, so a rollback can put
/// back the exact text (comments included) that last booted.
#[derive(Clone)]
struct LoadedConfig {
    config: KbConfig,
    /// `None` = there was no readable file and `config` is the default.
    file: Option<ConfigFile>,
}

#[derive(Clone)]
struct ConfigFile {
    text: String,
    permissions: std::fs::Permissions,
}

impl LoadedConfig {
    fn read(path: &std::path::Path) -> kb_core::Result<Self> {
        let file = ConfigFile::read(path)?;
        Ok(Self {
            config: KbConfig::from_toml_str(&file.text)?,
            file: Some(file),
        })
    }
}

impl ConfigFile {
    fn read(path: &std::path::Path) -> std::io::Result<Self> {
        use std::io::Read as _;
        let mut file = std::fs::File::open(path)?;
        let permissions = file.metadata()?.permissions();
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        Ok(Self { text, permissions })
    }

    /// Replace `path` with this text and these permissions: a sibling file,
    /// then a rename, so a reader sees the old file or the new one. The
    /// sibling is private until it has the final permissions, since the
    /// text can hold a secret.
    fn write(&self, path: &std::path::Path) -> std::io::Result<()> {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".tmp.{}", chrono::Utc::now().timestamp_micros()));
        let tmp = path.with_file_name(name);
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut out| {
                out.write_all(self.text.as_bytes())?;
                out.set_permissions(self.permissions.clone())?;
                out.sync_all()
            })
            .and_then(|()| std::fs::rename(&tmp, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        written
    }
}

/// Say at start what is wrong with the corpus of the desk: it is not there, or
/// a reader or guest link opens it.
fn warn_desk_corpus(config: &KbConfig) {
    for why in config.desk_warnings() {
        tracing::warn!("[server.capture] desk_kb: {why}");
    }
}

/// Put the file of the last good config back after `rejected` failed to
/// boot. A file that no longer holds what was rejected was edited since by
/// someone else, and is left alone.
fn restore_config_file(path: &std::path::Path, rejected: &LoadedConfig, good: &LoadedConfig) {
    let on_disk = std::fs::read_to_string(path).ok();
    if on_disk.as_deref() != rejected.file.as_ref().map(|f| f.text.as_str()) {
        tracing::warn!(
            path = %path.display(),
            "the config file changed again after the rejected save; left as it is"
        );
        return;
    }
    let restored = match &good.file {
        Some(file) => file.write(path),
        None => std::fs::remove_file(path),
    };
    match restored {
        Ok(()) => tracing::warn!(
            path = %path.display(),
            "put the previous config file back; the rejected config is gone from disk"
        ),
        Err(e) => tracing::error!(
            path = %path.display(),
            error = %e,
            "could not put the previous config file back; the next start will read the \
             rejected config"
        ),
    }
}

/// CE — load the config at `path`, falling back to `KbConfig::default()`
/// when it's missing/unreadable (mirrors the CLI's `load_config_or_default`
/// so a daemon can boot before `kb add`). The `kb daemon` / standalone
/// callers pre-load + propagate a parse error on a malformed file before
/// reaching `serve_loop`, so this default path is for the missing-file
/// case in practice.
fn load_config_for_serve(path: &std::path::Path) -> LoadedConfig {
    match LoadedConfig::read(path) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "config not loaded — using defaults");
            LoadedConfig {
                config: KbConfig::default(),
                file: ConfigFile::read(path).ok(),
            }
        }
    }
}

/// CE — structural equality via canonical TOML render (`KbConfig` doesn't
/// derive `PartialEq`). The rollback check uses it to tell whether the
/// failed config actually differs from last-good.
fn configs_equal(a: &KbConfig, b: &KbConfig) -> bool {
    match (a.to_string_pretty(), b.to_string_pretty()) {
        (Ok(sa), Ok(sb)) => sa == sb,
        _ => false,
    }
}

/// `serve` variant taking explicit `KbPaths` + the resolved config path.
/// Tests use this with `KbPaths::rooted_at(tmpdir, daemon_name)` to avoid
/// mutating process-global `XDG_*` env vars (which race under parallel
/// `cargo test`). Returns how the run ended so `serve_loop` can decide
/// whether to rebuild or exit.
pub async fn serve_with_paths(
    config: KbConfig,
    config_path: std::path::PathBuf,
    paths: KbPaths,
) -> Result<ServeOutcome> {
    let paths = Arc::new(paths);
    paths.ensure_dirs().context("create state dirs")?;

    // CE — bind FIRST, before spawning any per-kb tasks. A bad addr (e.g.
    // an unbindable port from a config edit) then fails here, before
    // anything is spawned, so the early `Err` leaks nothing — and in
    // `serve_loop` it triggers the last-good rollback.
    let addr = config.server.addr.clone();
    let listener = bind_with_retry(&addr).await?;
    let local_addr = listener.local_addr()?;

    // Reliability — when serving on the IPv4 loopback (the default
    // `127.0.0.1` bind), ALSO bind the IPv6 loopback `[::1]` on the same
    // port. On hosts where `localhost` resolves to `::1` first (a common
    // /etc/hosts or gai.conf ordering quirk), an IPv4-only bind leaves the
    // browser hitting a dead address — it then falls back to a stale
    // cached page, which looks like "the app won't update". Binding both
    // loopback families makes `localhost:<port>` and the
    // `*.artifacts.localhost` iframes resolve regardless of which family
    // the OS prefers, WITHOUT the LAN exposure of a `[::]` dual-stack bind.
    // Bound here, before any task spawns, so it shares invariant #13's
    // bind-before-spawn guarantee. Best-effort: a host with IPv6 disabled
    // (or a transient TIME_WAIT rebind clash) simply keeps the IPv4
    // listener. Skipped when the primary bind is already IPv6 or
    // non-loopback (an explicit operator choice we don't second-guess).
    let listener6 = if local_addr.is_ipv4() && local_addr.ip().is_loopback() {
        let addr6 = format!("[::1]:{}", local_addr.port());
        match bind_with_retry(&addr6).await {
            Ok(l) => {
                tracing::info!(addr = %addr6, "bound IPv6 loopback companion listener");
                Some(l)
            }
            Err(e) => {
                tracing::warn!(
                    addr = %addr6, error = %e,
                    "could not bind IPv6 loopback companion; serving IPv4 loopback only"
                );
                None
            }
        }
    } else {
        None
    };

    // deep-review X2 LOW — the annotator origin gate + the artifact
    // `frame-ancestors` CSP both key off a configured `[server] parent_origin`;
    // left at the dev default (or empty) the configured postMessage target
    // stays `'*'` and the CSP is the loopback-wildcard dev policy (see
    // `routes::artifact::postmessage_target`). That fits a loopback bind, but
    // on a public bind a SPA served from the public name can no longer frame
    // artifacts, and the annotator origin gate stays off. Warn so the
    // misconfig isn't invisible.
    {
        let p = config.server.parent_origin.as_str();
        let unconfigured =
            p.is_empty() || p == kb_core::config::ServerSection::DEFAULT_PARENT_ORIGIN;
        if !local_addr.ip().is_loopback() && unconfigured {
            tracing::warn!(
                addr = %local_addr,
                "serving on a non-loopback address with no [server] parent_origin set — \
                 artifact framing is limited to loopback ancestors (the dev default) and the \
                 annotator origin gate is disabled; set parent_origin to your SPA's origin"
            );
        }
    }

    // SEC-02 — where the DNS-rebinding `Host` guard fails open: a peer that
    // is neither loopback nor listed in `[server] trusted_proxies`, while
    // `[server] hostnames` is empty. The guard is decided on the RAW TCP peer
    // (`middleware::host_gate_applies_to_request`): loopback and listed proxy
    // hops are ALWAYS Host-checked, and the host of `parent_origin` is always
    // admitted. So the honest statements are (a) any other name arriving
    // through a listed proxy is refused until it is added to `hostnames`, and
    // (b) an UNLISTED non-loopback peer is not Host-checked at all. Warn on
    // the shapes where either matters: a non-loopback bind, a configured
    // proxy list, or `KB_ALLOW_NO_AUTH=1`. Refusing to start would take a
    // documented deployment down on upgrade, so the warning is the honest
    // middle - and it must describe what the code does, not what it once did.
    if !config.server.hostnames.is_empty() {
        tracing::info!(
            count = config.server.hostnames.len(),
            "loaded [server] hostnames — the Host allowlist is now enforced for every peer"
        );
    } else if !local_addr.ip().is_loopback()
        || !config.server.trusted_proxies.is_empty()
        || crate::middleware::allow_no_auth()
    {
        tracing::warn!(
            addr = %local_addr,
            allow_no_auth = crate::middleware::allow_no_auth(),
            "no [server] hostnames configured — the Host allowlist is enforced on loopback and \
             trusted_proxies peers only (the parent_origin host is always admitted, so the \
             name you publish keeps working; any OTHER name reaching this daemon through a \
             trusted proxy, e.g. a compose service name, is refused with 403), while a \
             non-loopback peer that is not listed in trusted_proxies is not Host-checked. \
             Set `[server] hostnames = [\"<each name you publish>\"]` for strict Host \
             checking on every peer."
        );
    }
    if crate::middleware::parent_origin_host(&config.server.parent_origin).is_none() {
        tracing::warn!(
            parent_origin = %config.server.parent_origin,
            "[server] parent_origin is not an http(s) origin with a host — the Host guard \
             cannot auto-admit it, so a proxied deploy must list its name in `hostnames`"
        );
    }
    warn_desk_corpus(&config);

    let started_at = chrono::Utc::now();
    let spa_dist = routes::spa::resolve_spa_dist();
    // v0.4 A2 — load the bearer-token file (None when absent → auth
    // disabled, the v0.3 personal-mode default).
    let mut auth = crate::state::AuthConfig::load(&paths.token_file())
        .with_context(|| format!("read {}", paths.token_file().display()))?;
    if auth.token.is_some() {
        tracing::info!(
            path = %paths.token_file().display(),
            "loaded bearer-token auth config"
        );
    }
    // v0.34 Y1 — multi-user token registry + identity ladder config.
    auth.tokens = crate::state::AuthConfig::load_tokens_registry(&paths.tokens_file());
    auth.operator = config.identity.operator.clone();
    auth.identity_header = config.identity.header.to_ascii_lowercase();
    // Security (deep-review P1 → P0 for productization): FAIL CLOSED on a
    // token-less public bind. A non-loopback listener with no bearer token
    // would otherwise expose every `/api/*` verb — including `DELETE /api/kb`
    // — to the whole network with no authentication. Refuse to start unless
    // the operator either configures a token or explicitly acknowledges that
    // an upstream proxy is the auth gate (`KB_ALLOW_NO_AUTH=1`). A `0.0.0.0`
    // bind reports a non-loopback `local_addr`, so this catches the common
    // "bound everything, forgot the token" mistake before the socket is live.
    // In `serve_loop` a first-boot `Err` here is fatal (no last-good to roll
    // back to); a bad *reload* rolls back to the last-good config.
    // v0.34 Y1: a non-empty multi-user registry also counts as "has auth".
    if crate::middleware::refuse_public_bind_without_auth(
        local_addr.ip().is_loopback(),
        auth.has_auth(),
        crate::middleware::allow_no_auth(),
    ) {
        anyhow::bail!(
            "refusing to serve on non-loopback address {local_addr} without a bearer token — \
             a token-less public bind would expose every /api verb (including DELETE /api/kb) \
             unauthenticated. Configure a token at {} (or a tokens registry at {}), then restart, \
             or set KB_ALLOW_NO_AUTH=1 to acknowledge that an upstream proxy provides authentication.",
            paths.token_file().display(),
            paths.tokens_file().display()
        );
    }
    // v0.7.1 C1 — resolve the trusted-proxy allowlist once and share the
    // Arc across the auth, rate-limit, and outbound-scrub layers so they
    // evaluate the same trusted set.
    // Entries may be IP literals or DNS names (a compose service name); names
    // are resolved here, once, before the first request, and re-resolved by a
    // background task spawned below.
    let (trusted_proxies, proxy_resolver) =
        crate::state::TrustedProxies::boot(&config.server.trusted_proxies).await;
    if !trusted_proxies.load().is_empty() {
        tracing::info!(
            count = trusted_proxies.load().len(),
            "loaded trusted_proxies"
        );
    }
    auth.trusted_proxies = trusted_proxies.clone();
    let rate_limits = crate::state::RateLimits::from_section(config.server.rate_limit.as_ref());
    // SEC-02 — the `Host` allowlist (and the `addr` host literal) is
    // resolved ONCE here, so the guard compares a request's Host label
    // against config entries in exactly the same shape.
    let origin =
        crate::state::OriginConfig::from_server_section(&config.server, trusted_proxies.clone())
            .with_reader(&config.reader)
            .with_guest_config(&config);
    let mut handles = KbHandles::new(paths.daemon_name.clone(), paths.clone(), started_at)
        .with_ui(config.ui.clone())
        .with_spa_dist(spa_dist)
        .with_auth(auth)
        .with_rate_limits(rate_limits)
        .with_origin(origin)
        .with_share(config.share.clone())
        // TM-track — resolve the detailed-metrics flag + pre-seed the per-kb
        // request map. MUST precede the kb loop: `handles.pipeline` is the Arc
        // threaded into each kb's storage actor + indexer below.
        .with_metrics(
            config.server.metrics,
            config.kb.keys().map(|k| k.as_str().to_string()),
        )
        .with_usage_counts(config.server.usage_counts)
        // CE — install the running config + the file it came from so
        // GET/PUT /api/config can read it + write edits back to the right
        // file (explicit --config or the home-local default).
        .with_config(config.clone(), config_path);

    // CE — background task handles, joined on shutdown/reload before the
    // kbs' storage + embedders drop so a reload doesn't leak them.
    let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    // S3 — install the daemon-global corpus mount table so the indexer's
    // session-capture hook can resolve a session's touched-file paths to the
    // artifact they edited in ANY corpus (the cross-corpus link, A4/A7).
    install_corpus_mounts(&config);
    // W3.A — install the `[projects.*]` registry beside it (same lifecycle:
    // fresh install here, re-install on a config-reload restart, #13).
    install_project_registry(&config);

    let embedders = make_embedders(&config, &paths)?;
    tasks.extend(bring_up_kbs(&config, &paths, &embedders, &mut handles).await?);
    // After the kbs, so that the two do not compete for the disk: nothing
    // answers before the kbs are open, and everything but a new vector does
    // before the models are loaded.
    tasks.push(start_embedders(
        &config,
        &embedders,
        &handles.embed_cache,
        handles.shutdown.subscribe(),
    ));
    drop(embedders);

    let handles = Arc::new(handles);
    // N7: spawn the request-rate ticker. Snapshots the atomic counter
    // every second, computes the delta, and emits a `metrics.tick`
    // SSE event with `requests_total` and `requests_last_sec`. Cheap
    // (1Hz, single Relaxed load) and the SSE bus is broadcast so
    // every connected TUI gets it.
    tasks.push(spawn_metrics_ticker(handles.clone()));
    // Keeps the usage counts of this daemon on its own disk. Joined in
    // `teardown_tasks`; the last write is below, after the drain.
    if let Some(h) = usage_counts::spawn_task(handles.clone()) {
        tasks.push(h);
    }
    // Re-resolve named `trusted_proxies` entries (no task for an IP-only list).
    if let Some(h) = proxy_resolver.spawn(handles.shutdown.subscribe()) {
        tasks.push(h);
    }
    // X1 — daemon-wide reactive event→webhook bridge. Spawns nothing when
    // `[webhooks]` is unset; when set, one subscriber POSTs selected events
    // to the configured URL. Joined in `teardown_tasks` like every task here.
    if let Some(h) = spawn_webhook_bridge(
        handles.bus.clone(),
        handles.shutdown.subscribe(),
        config.webhooks.clone(),
    ) {
        tasks.push(h);
    }
    // A slate write cut off by a kill leaves its temporary file behind.
    // Before the listener serves, so no write is in flight.
    routes::slates::remove_leftover_meta_tmp(&handles.paths);
    routes::slates::settle_at_start(&handles.paths);
    // Push messages to the devices registered for them. It dials nobody while
    // there is none. Joined in `teardown_tasks` like the bridge above.
    tasks.push(terminal::push::spawn(handles.clone()));
    // R3 — daemon-wide opt-in retention prune. Spawns NOTHING unless
    // `[retention]` sets at least one window; when set, one daily task (also
    // running once at boot) deletes history + reading_sections rows older than
    // the window across every kb. Joined in `teardown_tasks` like every task
    // here, so an in-process config reload can't leak it.
    if let Some(h) = spawn_retention_prune(handles.clone(), &config.retention) {
        tasks.push(h);
    }
    // Daemon-wide opt-in export schedule. Spawns NOTHING unless
    // `[backup] schedule_hours` is a positive integer. When set, one task
    // (running at boot only when a backup is owed) writes an export tarball
    // per kb via the in-process writer — never the `kb` binary. A schedule with no
    // `remote_cmd` already WARNs at config load; do not warn again here.
    // Joined in `teardown_tasks` like the retention prune above.
    if let Some(h) = spawn_backup_schedule(handles.clone(), &config.backup) {
        tasks.push(h);
    }
    // Books that are kept up to date in Folio, and the notes that come back.
    // Nothing without a Folio in `[ebook]`.
    if let Some(h) = books::spawn(handles.clone(), config.ebook.as_ref()) {
        tasks.push(h);
    }
    // L2 — daemon log-file retention. Always on (validated ≥ 1 day, default
    // 14): one daily task (first tick at boot) deletes aged
    // `<state>/log/kb.ndjson.*` files. Joined in `teardown_tasks` like the
    // R3 prune above.
    tasks.push(spawn_log_retention_prune(
        handles.clone(),
        config.server.log_retention_days,
    ));
    // DISP42 — a restart ends every permission request still waiting for the
    // operator (the hook that asked died with the old process), eagerly, so
    // no card outlives it. One-shot; inert unless `[dispatch] enabled`.
    tasks.push(routes::dispatch_perm::spawn_boot_expiry(handles.clone()));
    // OMPATTEST — after a boot, bind the sessions the runner attests to
    // their terminals (a session that waits for the operator never beats).
    // Inert unless `[terminal]` is enabled; watches the shutdown signal and
    // is joined in `teardown_tasks` (#13).
    tasks.push(terminal::rebind::spawn_boot_sweep(handles.clone()));
    // Captures of the last days that were stored before captures counted
    // their tokens by time are counted once, slowly. Inert unless `[terminal]`
    // is enabled.
    tasks.push(terminal::usage_by_session::spawn_count_missing(
        handles.clone(),
    ));
    // Reads each new capture for the session it was copied from, and tells the
    // pages when a link changed. Watches the shutdown signal and is joined in
    // `teardown_tasks` (#13).
    tasks.push(session_links::spawn_reader(handles.clone()));
    // The index of all that was said in conversations (`[sessions]
    // everything_said`), or the end of it where it is switched off. Watches the
    // shutdown signal and is joined in `teardown_tasks` (#13).
    tasks.push(said::spawn_feeder(
        handles.clone(),
        config.sessions.everything_said(),
    ));
    // GHOST1 — the guest surface's token-store diff (5 s) and access-log
    // fsync (1 s). Starts nothing when `[guest]` is not mounted; both exit
    // on the shutdown watch and are joined in `teardown_tasks` (#13).
    tasks.extend(routes::guest::spawn_tasks(handles.clone()));
    tasks.extend(terminal::pause_tick::spawn_tasks(handles.clone()));
    // The messages marked "send when done". Watches the shutdown signal and is
    // joined in `teardown_tasks` (#13); one cut off on its way out is never
    // sent again.
    tasks.push(terminal::when_done::spawn_task(handles.clone()));
    tasks.push(terminal::asks::spawn_task(handles.clone()));
    // The saved launches with a timer. Watches the shutdown signal and is joined
    // in `teardown_tasks` (#13); one cut off on its way out is told as such by the
    // next daemon.
    tasks.push(terminal::timers::spawn_task(handles.clone()));
    // The ideas in line. Watches the shutdown signal and is joined in
    // `teardown_tasks` (#13); one cut off on its way out is told as such by the next
    // daemon.
    tasks.push(terminal::idea_queue::spawn_task(handles.clone()));
    // The sessions of the repositories that are fetched. Watches the shutdown signal
    // and is joined in `teardown_tasks` (#13); the runner knows which still wait.
    tasks.push(terminal::clones::spawn_task(handles.clone(), true));
    // The terminals that go on by themselves after a turn that failed. Watches
    // the shutdown signal and is joined in `teardown_tasks` (#13); one cut off on
    // its way out counts as told, and the next daemon looks whether it was heard.
    tasks.push(terminal::go_on::spawn_task(handles.clone()));
    // Opens again what a restart of the machine closed, when the operator asks.
    // Watches the shutdown signal and is joined in `teardown_tasks` (#13); a start
    // cut off on its way out is looked for by the next daemon.
    tasks.push(terminal::restart::spawn_task(handles.clone()));
    // The merges the operator waits for. Watches the shutdown signal and is joined
    // in `teardown_tasks` (#13).
    tasks.push(terminal::pulls::spawn_task(handles.clone()));
    // The web files into memory, after the kbs so that the two do not compete
    // for the disk. Joined in `teardown_tasks`.
    tasks.push(routes::spa::spawn_load(handles.clone()));
    // One-shot startup auto-compact for kbs whose lance dataset has
    // shredded into many small fragments / many manifest versions. The
    // helper inspects each kb's dataset shape via `dataset_stats()`
    // and spawns a background `compact_all()` per kb that crosses the
    // heuristic. Per-kb so a single fragmented dataset doesn't delay
    // the rest from coming up; the storage actor's single-writer queue
    // already serialises the compact against any pending writes.
    let compact_tasks = spawn_startup_compact(handles.clone());
    // Captured before `build_router` consumes `handles`: `shutdown_signal`
    // flips this on the OS signal, which both ends every `/api/events` SSE
    // stream and starts the bounded-drain clock below.
    let shutdown_tx = handles.shutdown.clone();
    // CE — outcome flags read after the drain. `terminate` (OS signal)
    // wins over `restart_requested` (a config PUT) so a SIGTERM mid-restart
    // still stops the daemon.
    let terminate = handles.terminate.clone();
    let restart_requested = handles.restart_requested.clone();
    // Captured before `build_router` consumes `handles`: the daemon-wide
    // query-embed cache, persisted on teardown so hot queries survive both the
    // OS-signal shutdown and the CE in-process restart (the loop re-enters
    // `serve_with_paths` → `KbHandles::new` → `load_or_new` reloads it).
    let embed_cache = handles.embed_cache.clone();
    let metrics = handles.metrics.clone();
    let app = build_router(handles);
    // listener + local_addr were bound up-front (before task spawns).
    tracing::info!(addr = %local_addr, daemon = %paths.daemon_name, "kb-server listening");

    // v0.4 C1 — opt-in mDNS advertise. The returned ServiceDaemon
    // must outlive the server task so the multicast registration
    // stays alive; `_mdns` parks it in scope until `axum::serve`
    // returns.
    let _mdns = if config.server.mdns {
        match crate::mdns::advertise(&paths.daemon_name, local_addr) {
            Ok(handle) => Some(handle),
            Err(e) => {
                tracing::warn!(error = %e, "mdns advertise failed; continuing without it");
                None
            }
        }
    } else {
        None
    };

    // v0.4 A2 — `into_make_service_with_connect_info` wires the
    // `ConnectInfo<SocketAddr>` extractor that auth_bearer uses for
    // loopback bypass detection.
    //
    // Deep-review LOW (graceful shutdown): listen for SIGTERM /
    // SIGINT and stop accepting new connections, then await axum's
    // graceful drain. Once axum returns, the storage actor + watcher
    // get dropped — the actor's mpsc receive loop ends cleanly and
    // any in-flight `handle.foo().await` callers see their oneshot
    // dropped (returning Err), which is exactly the behaviour callers
    // already cope with on shutdown. Without this hook, SIGTERM
    // aborted axum mid-request and any inflight HTTP handler that had
    // already 200'd but not yet flushed the storage message could
    // lose data.
    let server = axum::serve(
        nodelay(listener),
        app.clone()
            .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(shutdown_tx.clone(), terminate.clone()));

    // Reliability — serve the SAME router on the IPv6 loopback companion
    // (bound up-front above). A fresh `shutdown_signal` future + the same
    // shutdown watch means both listeners drain together on stop/reload.
    let server6 = listener6.map(|l6| {
        axum::serve(
            nodelay(l6),
            app.clone()
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(shutdown_signal(shutdown_tx.clone(), terminate.clone()))
    });

    // Bound the graceful drain. SSE streams close on the shutdown watch, so
    // a normal drain finishes promptly; the deadline is the backstop that
    // guarantees the process exits inside the operator's `kb daemon stop`
    // window even if some connection ignores the close. Both listeners are
    // awaited together — `try_join!` short-circuits if either serve loop
    // errors, and both observe the same drain deadline.
    run_with_drain_deadline(
        async move {
            match server6 {
                Some(s6) => {
                    tokio::try_join!(
                        async { server.await.context("axum::serve (IPv4 loopback)") },
                        async { s6.await.context("axum::serve (IPv6 loopback)") },
                    )?;
                    Ok(())
                }
                None => server.await.context("axum::serve"),
            }
        },
        shutdown_tx.subscribe(),
        Duration::from_secs(GRACEFUL_DRAIN_SECS),
    )
    .await?;

    // CE — the shutdown watch has fired; cancel + join the background
    // tasks so their storage/embedder/bus clones drop. On the current
    // single-shot path this is just clean teardown; CE4's reload loop
    // depends on it so a restart doesn't leak tasks or kb-embedder
    // subprocesses. Startup-compact passes are aborted (transactional —
    // an interrupted compaction just doesn't finish); the cancellable
    // loops get a bounded join (they observe the same shutdown watch).
    teardown_tasks(tasks, compact_tasks).await;

    // Persist the query-embed cache AFTER the drain (in-flight searches have
    // finished, so the snapshot is final). Best-effort — a save failure is
    // logged, never fatal, and never blocks the outcome.
    if let Err(e) = embed_cache.save(&paths.embed_cache_file()) {
        tracing::warn!(error = %e, "failed to persist query-embed cache");
    }
    // Before an in-process restart opens the same file again.
    if let Some(usage) = &metrics.usage {
        usage.tick(usage_counts::today(), true);
    }

    // CE — decide the outcome. terminate (real stop) wins; else a config
    // PUT asked for a restart; else a plain shutdown (e.g. /api/shutdown).
    use std::sync::atomic::Ordering;
    let outcome = if terminate.load(Ordering::SeqCst) {
        ServeOutcome::Shutdown
    } else if restart_requested.load(Ordering::SeqCst) {
        ServeOutcome::Restart
    } else {
        ServeOutcome::Shutdown
    };
    Ok(outcome)
}

/// Send small writes at once (TCP_NODELAY). Terminal echo frames are a few
/// bytes each, and Nagle's algorithm may hold one back until the previous is
/// acknowledged.
fn nodelay(listener: TcpListener) -> TapIo<TcpListener, fn(&mut TcpStream)> {
    fn set(stream: &mut TcpStream) {
        if let Err(e) = stream.set_nodelay(true) {
            tracing::debug!(error = %e, "could not set TCP_NODELAY");
        }
    }
    listener.tap_io(set as fn(&mut TcpStream))
}

/// CE — bind with a short bounded retry. After an in-process restart the
/// previous listener has just dropped; tokio sets SO_REUSEADDR so a
/// same-addr rebind normally succeeds at once, but a connection lingering
/// in TIME_WAIT can briefly hold the port. Retry a few times before
/// giving up (which, in `serve_loop`, triggers last-good rollback).
async fn bind_with_retry(addr: &str) -> Result<TcpListener> {
    let mut last_err = None;
    for attempt in 0..5 {
        match TcpListener::bind(addr).await {
            Ok(l) => return Ok(l),
            Err(e) => {
                tracing::warn!(addr, attempt, error = %e, "bind failed; retrying in 200ms");
                last_err = Some(e);
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
    Err(last_err.expect("loop ran ≥1 time")).with_context(|| format!("bind {addr} (after retries)"))
}

/// CE — cancel one-shot compaction tasks + bounded-join the cancellable
/// background tasks after the shutdown watch has fired. Total wait is
/// bounded by `GRACEFUL_DRAIN_SECS` across all handles (each task already
/// observed the shutdown signal, so this is a backstop, not the norm).
/// A task still running then (a backup in the middle of a copy) is aborted:
/// left alone it would keep the old `KbHandles`, and with them the storage
/// actors and embedders, next to the ones a restart brings up. A copy or a
/// `tar` already running on the blocking pool goes on to its end; it holds only
/// paths and removes its own staging tree.
async fn teardown_tasks(
    tasks: Vec<tokio::task::JoinHandle<()>>,
    compact_tasks: Vec<tokio::task::JoinHandle<()>>,
) {
    for t in &compact_tasks {
        t.abort();
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(GRACEFUL_DRAIN_SECS);
    let mut late = Vec::new();
    for mut t in tasks.into_iter().chain(compact_tasks) {
        if tokio::time::timeout_at(deadline, &mut t).await.is_err() {
            t.abort();
            late.push(t);
        }
    }
    // An abort lands at the task's next await, so this is short; the bound is
    // for one that never reaches it.
    let deadline = tokio::time::Instant::now() + ABORT_GRACE;
    for t in late {
        let _ = tokio::time::timeout_at(deadline, t).await;
    }
}

/// How long [`teardown_tasks`] waits, in total, for the tasks it aborted.
const ABORT_GRACE: Duration = Duration::from_millis(500);

/// Maximum time the graceful drain may run after the shutdown signal fires
/// before `serve` returns anyway (dropping the server future, which aborts
/// any still-open connections). Comfortably inside `kb daemon stop`'s 10 s
/// SIGTERM wait so a clean stop never escalates to SIGKILL.
const GRACEFUL_DRAIN_SECS: u64 = 5;

/// Run `server` to completion, but once `shutdown` flips to `true` give the
/// graceful drain at most `grace` before returning regardless. The deadline
/// clock starts when the signal fires (not when serving starts), so a
/// long-running daemon is unaffected until shutdown. Returns the server's
/// own result if it finishes first; `Ok(())` if the deadline wins.
async fn run_with_drain_deadline<F>(
    server: F,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
    grace: Duration,
) -> Result<()>
where
    F: std::future::Future<Output = Result<()>>,
{
    tokio::pin!(server);
    tokio::select! {
        res = &mut server => res,
        _ = async move {
            // Resolves when the signal fires (or every sender is dropped),
            // then waits out the grace period.
            let _ = shutdown.wait_for(|&down| down).await;
            tokio::time::sleep(grace).await;
        } => {
            tracing::warn!(
                grace_secs = grace.as_secs(),
                "graceful drain exceeded deadline; forcing shutdown \
                 (a connection ignored the close — likely a long-lived SSE client)"
            );
            Ok(())
        }
    }
}

/// N7+N8: 1Hz metrics ticker. Reads the atomic request counter +
/// storage-channel depth snapshots and broadcasts a `metrics.tick`
/// SSE event so consumers (the TUI's TRAFFIC tab) can plot a real
/// req/sec metric and a backpressure gauge.
fn spawn_metrics_ticker(handles: Arc<crate::state::KbHandles>) -> tokio::task::JoinHandle<()> {
    use std::sync::atomic::Ordering;
    use tokio::time::{interval, Duration};
    // CE — exit on shutdown so an in-process reload doesn't leak the
    // ticker (which would double the `metrics.tick` rate each restart).
    let mut shutdown = handles.shutdown.subscribe();
    tokio::spawn(async move {
        let mut ticker = interval(Duration::from_secs(1));
        // Skip the first immediate tick — the delta would be 0 anyway,
        // and avoiding it keeps the very first SSE consumer from
        // seeing a "tick fired before any traffic" event.
        ticker.tick().await;
        let mut prev_total: u64 = 0;
        // Per model: whether its embedder lived at the last probe, and its
        // respawns.
        let mut probed: std::collections::HashMap<&'static str, (bool, u64)> =
            std::collections::HashMap::new();
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = ticker.tick() => {}
            }
            let curr_total = handles.metrics.total.load(Ordering::Relaxed);
            let last_sec = curr_total.saturating_sub(prev_total);
            prev_total = curr_total;
            // N8: take a max-over-kbs sample of the storage channel
            // depth. Each kb has its own storage actor (per the
            // single-writer invariant); summing would obscure which
            // is back-pressured. Max highlights the worst case — the
            // most useful signal for the operator.
            let queue_depth: u32 = handles
                .kbs
                .values()
                .map(|ctx| ctx.storage.queue_depth() as u32)
                .max()
                .unwrap_or(0);
            handles
                .metrics
                .storage_channel_depth
                .store(queue_depth, Ordering::Relaxed);
            // P3+P4: per-route snapshot. Each route's cumulative
            // count + p50/p95 from its bucket histogram. The vec is
            // `RouteKind::ALL` and grows with the enum — 9 entries now
            // (Sessions was inserted at 7, Other is 8).
            let routes: Vec<serde_json::Value> = crate::state::RouteKind::ALL
                .iter()
                .map(|k| {
                    let m = &handles.metrics.by_route[*k as usize];
                    let count = m.count();
                    let buckets = m.buckets_snapshot();
                    let p50 = crate::state::percentile_ms(&buckets, 0.5);
                    let p95 = crate::state::percentile_ms(&buckets, 0.95);
                    serde_json::json!({
                        "kind": k.label(),
                        "count": count,
                        "p50_ms": p50,
                        "p95_ms": p95,
                    })
                })
                .collect();
            // v0.16 Q-track — proactive embedder liveness. Probe each
            // DISTINCT embedder subprocess (kbs sharing a model share one)
            // off the async runtime: a cheap `try_wait` notices an idle
            // death (e.g. an OOM-kill between requests) the request path
            // wouldn't, and recovers it now so search doesn't silently
            // degrade to keyword-only on the user's request. `spawn_blocking`
            // keeps the (rare) ONNX-reloading respawn off the runtime; the
            // probe takes the embedder's own `std::sync::Mutex`, so it can't
            // race a concurrent mid-request respawn, and it never waits for
            // it: whoever holds it embeds a document or loads the model, and
            // the tick must come every second. Aggregated daemon-wide:
            // `degraded` iff any embedder is currently unrecoverable or still
            // loading, `respawn_count` is the cumulative crash count (a
            // climbing value is the "embedder keeps dying" signal).
            let mut embedder_degraded = false;
            let mut embedder_respawn_count: u64 = 0;
            for emb in handles.unique_embedders() {
                let model = crate::embed_cache::embedder_model_name(&emb);
                // One that waits for its turn in `start_embedders` must not be
                // started here, beside the one that loads.
                let starting = handles.embed_cache.is_starting(model);
                let probe = tokio::task::spawn_blocking(move || {
                    if starting {
                        return None;
                    }
                    let mut guard = match emb.try_lock() {
                        Ok(guard) => guard,
                        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
                        Err(std::sync::TryLockError::WouldBlock) => return None,
                    };
                    Some((guard.ensure_alive(), guard.respawn_count()))
                });
                if let Ok(Some(state)) = probe.await {
                    probed.insert(model, state);
                }
                let (alive, respawns) = probed.get(model).copied().unwrap_or((!starting, 0));
                if !alive {
                    embedder_degraded = true;
                }
                embedder_respawn_count = embedder_respawn_count.saturating_add(respawns);
            }
            // v0.24 T1 — mirror the probe result into the shared metrics
            // struct so `GET /api/metrics` reports embedder health without
            // an SSE subscription (kb metrics / kb fleet status read it).
            handles
                .metrics
                .embedder_degraded
                .store(embedder_degraded, Ordering::Relaxed);
            handles
                .metrics
                .embedder_respawn_count
                .store(embedder_respawn_count, Ordering::Relaxed);
            handles.bus.emit(
                "metrics.tick",
                serde_json::json!({
                    "requests_total": curr_total,
                    "requests_last_sec": last_sec,
                    // SW1 — live `/api/events` consumers (SPA tabs or the
                    // shared worker, kb-cli watchers). Additive field;
                    // SPA parsers ignore unknown keys.
                    "sse_subscribers":
                        handles.metrics.sse_clients.load(Ordering::Relaxed),
                    "storage_channel_depth": queue_depth,
                    "storage_channel_capacity":
                        kb_core::storage::actor::StorageHandle::queue_capacity() as u32,
                    "routes": routes,
                    "embedder_degraded": embedder_degraded,
                    "embedder_respawn_count": embedder_respawn_count,
                }),
            );
        }
    })
}

/// X1 — daemon-wide event→webhook bridge. One task subscribes to the
/// firehose and POSTs every envelope whose `type` is in `types` to `url`.
/// This is the smallest proof that the event bus is a plugin substrate: a
/// direct clone of the per-kb history-ring subscriber (`bus.subscribe()` →
/// filter → act), but the action is an outbound POST instead of a ring push.
///
/// Read-only + post-emit, so it respects every security invariant — it adds
/// no inbound surface and never writes storage. Returns `None` when no `url`
/// / no `types` are configured, so an unconfigured daemon spawns nothing.
///
/// Like every other background task it watches the shutdown watch and is
/// joined in `teardown_tasks`, so an in-process config reload (CE) can't leak
/// it or double up POSTs. The POST is `await`ed (bounded by `timeout_ms`)
/// only to log the outcome; a slow endpoint makes this subscriber lag and
/// drop events (logged) — never daemon backpressure (the bounded-bus
/// invariant). Webhook consumers must therefore tolerate gaps, exactly like
/// any `/api/events` subscriber.
fn spawn_webhook_bridge(
    bus: Arc<EventBus>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
    webhooks: Option<kb_core::config::WebhooksSection>,
) -> Option<tokio::task::JoinHandle<()>> {
    let webhooks = webhooks?;
    let url = webhooks.url.trim().to_string();
    if url.is_empty() || webhooks.types.is_empty() {
        return None;
    }
    let allow_private = webhooks.allow_private;
    // Fail closed at spawn on syntax / IP-literal policy so a bad config
    // never starts a subscriber. Hostname resolution + the connect-IP pin
    // happen per-POST in `prepare_webhook_dial` (off the runtime), so no
    // blocking DNS runs here or on the config-validate path.
    if let Err(msg) = kb_core::webhook_url::validate_webhook_url(&url, allow_private) {
        tracing::warn!(url = %url, error = %msg, "webhook bridge: url refused; bridge disabled");
        return None;
    }
    let types: std::collections::HashSet<String> = webhooks.types.into_iter().collect();
    let timeout = Duration::from_millis(webhooks.timeout_ms.unwrap_or(5000));
    tracing::info!(url = %url, types = ?types, allow_private, "event→webhook bridge enabled");
    let mut rx = bus.subscribe();
    Some(tokio::spawn(async move {
        loop {
            // The POST is deliberately AWAITED outside the `select!` arm: a
            // `select!` arm body that awaits would keep the macro's `Out`
            // enum (which can hold the `watch::Ref` from `wait_for`, a
            // `!Send` guard) alive across the await, making the task future
            // un-spawnable. So the select only yields the next envelope.
            let env = tokio::select! {
                _ = shutdown.wait_for(|&d| d) => break,
                r = rx.recv() => match r {
                    Ok(env) => env,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(skipped = n, "webhook bridge lagged; dropped events (slow endpoint)");
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            };
            if !types.contains(&env.type_) {
                continue;
            }
            // Said before, to the daemon that ran then: whoever turns these
            // into notifications would tell it again.
            if env.type_ == "session.state" && env.payload["resent"] == true {
                continue;
            }
            // Resolve + policy-filter *then* pin those addrs on the client so
            // reqwest cannot re-resolve to a blocked IP (DNS rebinding TOCTOU).
            // No redirects (below): a 302 must not retarget past the pin.
            // `getaddrinfo` is blocking, so resolve OFF the runtime.
            let dial = {
                let url = url.clone();
                tokio::task::spawn_blocking(move || {
                    kb_core::webhook_url::prepare_webhook_dial(&url, allow_private)
                })
                .await
            };
            let dial = match dial {
                Ok(Ok(d)) => d,
                Ok(Err(msg)) => {
                    tracing::warn!(
                        url = %url, error = %msg, event = %env.type_,
                        "webhook POST skipped (url policy)",
                    );
                    continue;
                }
                Err(join_err) => {
                    tracing::warn!(
                        url = %url, error = %join_err, event = %env.type_,
                        "webhook POST skipped (resolve task failed)",
                    );
                    continue;
                }
            };
            let client = match reqwest::Client::builder()
                .timeout(timeout)
                .redirect(reqwest::redirect::Policy::none())
                .resolve_to_addrs(&dial.domain, &dial.addrs)
                .build()
            {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(
                        url = %url, error = %e, event = %env.type_,
                        "webhook POST skipped (client build)",
                    );
                    continue;
                }
            };
            match client.post(&dial.url).json(&env).send().await {
                Ok(resp) if resp.status().is_success() => {}
                Ok(resp) => tracing::warn!(
                    url = %url, status = %resp.status(), event = %env.type_,
                    "webhook POST returned non-2xx",
                ),
                Err(e) => tracing::warn!(
                    url = %url, error = %e, event = %env.type_,
                    "webhook POST failed",
                ),
            }
        }
    }))
}

/// Fragments-per-row above which we consider the dataset shredded
/// enough to compact at startup. Lance creates one fragment per
/// `merge_insert` (one per indexed file), so a healthy reindexed kb
/// sits at ~1 fragment/row; we tolerate up to 8 before kicking off
/// maintenance. Threshold picked empirically — the `platform` kb at
/// 397 rows / 2 592 fragments (6.5×) had degraded into 5–10 s hybrid
/// queries, so the bar wants to land below that ratio.
const COMPACT_FRAGMENTS_PER_ROW: u64 = 8;
/// Hard cap on the version count alone: a long-running daemon that
/// barely writes still accumulates manifest versions over time, and
/// past a few hundred the per-query overhead of consulting them adds
/// up even when the fragment ratio looks fine. 200 matches the
/// observed sweet spot from `docs/spike-findings.md` benchmarks
/// (lance's own default prune window leaves more than this only when
/// writes outpace cleanup, which is exactly the case we want to
/// catch).
const COMPACT_MAX_VERSIONS: u64 = 200;

/// Rows per fragment production compaction aims for. Same constant the
/// compact pass passes to `CompactionOptions` — lance's own default is
/// `1024 * 1024`, which makes every kb fragment a permanent candidate.
const COMPACT_TARGET_ROWS_PER_FRAGMENT: u64 =
    kb_core::storage::lance::COMPACT_TARGET_ROWS_PER_FRAGMENT as u64;

/// Fragments above `ceil(rows / COMPACT_TARGET_ROWS_PER_FRAGMENT)` that
/// warrant a pass, in both startup and periodic modes.
///
/// This replaces lancedb's `small_fragments >= 32`. That count uses a
/// 100_000-row threshold, so on every kb corpus `small_fragments ==
/// fragments` and the old bar was "fragment count ≥ 32". A pass dropped
/// that to ~3, then ~30 captures pushed it back over — the comment that
/// called the trigger self-resolving was wrong. 32 is the same absolute
/// slack, now measured against the fragment count a 2048-row target
/// actually produces: `(rows=5000, fragments=33)` is excess 30 and does
/// not fire; `(rows=5000, fragments=200)` does.
const COMPACT_EXCESS_FRAGMENTS: u64 = 32;

/// SC1 — fallback cadence for the periodic auto-compact check when the
/// reconcile pass is disabled (`reconcile_secs = 0`). Pre-SC1 the check
/// rode the reconcile loop, so disabling reconcile silently disabled
/// periodic compaction too. 300 s matches the check's spirit (cheap
/// manifest reads, self-throttling optimize) without re-introducing a
/// coupling knob.
const COMPACT_CHECK_SECS_DEFAULT: u64 = 300;

/// SC1 — the periodic auto-compact ticker's cadence: follows
/// `reconcile_secs` when the reconcile pass is on (the pre-SC1 rhythm),
/// else [`COMPACT_CHECK_SECS_DEFAULT`]. Never zero — the compact loop is
/// always spawned.
fn compact_check_interval_secs(reconcile_secs: u64) -> u64 {
    if reconcile_secs > 0 {
        reconcile_secs
    } else {
        COMPACT_CHECK_SECS_DEFAULT
    }
}

/// FNV-1a 64. `DefaultHasher` is randomly seeded per process, so it
/// cannot be a stable per-kb offset across restarts.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// First reconcile delay: a stable per-kb offset in `(0, interval]`.
///
/// `interval_at(now + interval, interval)` phase-locks every corpus onto
/// the same instant. The steady period stays `interval`; only the first
/// deadline moves, and it stays inside one interval. A zero slot maps to
/// the full interval so the tick never fires at `now` (that would stack
/// on the watcher's startup walk). Intervals shorter than 2 ms cannot be
/// split and stay aligned.
fn reconcile_first_delay(kb: &str, interval: Duration) -> Duration {
    let millis = interval.as_millis();
    if millis <= 1 {
        return interval;
    }
    let slot = u128::from(fnv1a64(kb.as_bytes())) % millis;
    if slot == 0 {
        return interval;
    }
    match u64::try_from(slot) {
        Ok(ms) => Duration::from_millis(ms),
        Err(_) => interval,
    }
}

/// Decide whether a dataset warrants compaction.
///
/// The steady-state trigger, honoured in both modes, is fragment excess
/// over `ceil(rows / `[`COMPACT_TARGET_ROWS_PER_FRAGMENT`]`)`. It is not
/// lancedb's `small_fragments`: that count uses a 100_000-row threshold,
/// so `small_fragments == fragments` on every kb corpus and a `>= 32`
/// bar never stays satisfied. See [`COMPACT_EXCESS_FRAGMENTS`].
///
/// The startup path (`periodic == false`) additionally honours the
/// fragments-per-row ratio (pathologically fragmented tiny corpora the
/// excess bar does not cover) and the absolute version cap (manifest
/// pile-up). Both are safe at startup: it runs once, and versions left
/// from previous days are outside the prune retention window so a prune
/// actually removes them.
///
/// The periodic path deliberately does NOT honour the version cap:
/// inside the retention window those versions can't be pruned, so a
/// version-cap trigger would re-fire on every tick forever. `rows == 0`
/// suppresses both the excess and ratio terms so an empty dataset
/// doesn't trip on a leftover fragment count.
fn wants_compaction(rows: u64, fragments: u64, versions: u64, periodic: bool) -> bool {
    if fragment_excess(rows, fragments) >= COMPACT_EXCESS_FRAGMENTS {
        return true;
    }
    if periodic {
        return false;
    }
    let frag_per_row = fragments.checked_div(rows).unwrap_or(0);
    frag_per_row > COMPACT_FRAGMENTS_PER_ROW || versions > COMPACT_MAX_VERSIONS
}

/// Fragments beyond what a compacted corpus of `rows` should hold.
/// `0` when `rows == 0` (no excess, no ratio).
fn fragment_excess(rows: u64, fragments: u64) -> u64 {
    if rows == 0 {
        return 0;
    }
    let expected = rows.div_ceil(COMPACT_TARGET_ROWS_PER_FRAGMENT);
    fragments.saturating_sub(expected)
}

/// Refuse a re-compact while `elapsed` since the last successful pass is
/// still under 10× that pass's duration.
///
/// `None` (never compacted) never skips — a first pass must still run.
/// A zero duration never skips: `elapsed < 0` is impossible, and recording
/// a 0 must not lock the corpus out forever.
fn compact_backoff_skip(last_duration: Option<Duration>, elapsed: Duration) -> bool {
    match last_duration {
        None => false,
        Some(d) if d.is_zero() => false,
        Some(d) => elapsed < d.saturating_mul(10),
    }
}

/// How long a pass that merged nothing holds the next one back while the
/// fragment count stays about the same.
const COMPACT_FUTILE_RETRY: Duration = Duration::from_secs(3_600);

/// The last pass of one kb's ticker, when it left no fewer fragments than it
/// found.
#[derive(Debug, Clone, Copy)]
struct FutilePass {
    ended: std::time::Instant,
    /// Fragments the pass started from.
    fragments: u64,
}

/// What a finished pass leaves behind for the next tick. The measure is the
/// NET reduction: rewriting one fragment into one is as futile as doing
/// nothing.
fn futile_pass(before: u64, out: &kb_core::storage::lance::CompactStats) -> Option<FutilePass> {
    (out.fragments_removed <= out.fragments_added).then(|| FutilePass {
        ended: std::time::Instant::now(),
        fragments: before,
    })
}

/// Refuse to repeat a futile pass until the fragment count has moved by a
/// whole [`COMPACT_EXCESS_FRAGMENTS`] or [`COMPACT_FUTILE_RETRY`] is over.
///
/// Lance merges only neighbouring fragments covered by the same index
/// segments. A corpus above the [`wants_compaction`] bar with nothing to merge
/// is a defect, not a normal state: a vector index in many segments was one,
/// and `compact_all` now drops it first. This is the brake for the next one.
/// The bar alone would run a pass on every tick, for good, and 10x a
/// sub-second pass ([`compact_backoff_skip`]) is shorter than a tick.
/// The count is compared with slack because ordinary writes move it by one;
/// the time limit is there because an index update can make fragments mergeable
/// at an unchanged count.
fn futile_backoff_skip(last: &FutilePass, fragments: u64, elapsed: Duration) -> bool {
    elapsed < COMPACT_FUTILE_RETRY && fragments.abs_diff(last.fragments) < COMPACT_EXCESS_FRAGMENTS
}

/// Inspect one kb's dataset and, if [`wants_compaction`] trips, run
/// `compact_all` through the storage actor. Shared by the startup pass
/// and the periodic ticker; `trigger` (`"startup"` | `"periodic"`)
/// tags the log lines + `maintenance.compact.*` SSE envelopes.
///
/// Reads route through the same per-kb actor, so a compaction pass
/// briefly blocks search for this kb while it runs. Acceptable because
/// the periodic trigger only fires when fragment count is well above
/// `ceil(rows / target)`, and a pass normally merges the sub-target
/// fragments so the excess drops. It does not self-resolve via lancedb's
/// `small_fragments` (100_000-row threshold): that count equals
/// `fragments` on every kb corpus.
///
/// When a pass does not lower the count, [`futile_backoff_skip`] holds the
/// next one back. `futile` is that memory: the ticker keeps it between ticks,
/// the startup pass starts from `None`. What a held pass delays with it, by at
/// most [`COMPACT_FUTILE_RETRY`]: the chunk table's optimize. The storage actor
/// does the rest on its own schedule: it updates the indexes, sweeps orphaned
/// index directories after each update, and prunes old versions.
///
/// A pass that would otherwise run is skipped while
/// [`compact_backoff_skip`] is inside 10× the last successful duration
/// recorded on the storage actor.
async fn maybe_compact_kb(
    kb: &str,
    storage: &kb_core::storage::StorageHandle,
    bus: &kb_core::events::EventBus,
    periodic: bool,
    futile: &mut Option<FutilePass>,
) {
    let trigger = if periodic { "periodic" } else { "startup" };
    let stats = match storage.dataset_stats().await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(kb = %kb, trigger, error = %e, "auto-compact: dataset_stats failed");
            return;
        }
    };
    if !wants_compaction(stats.rows, stats.fragments, stats.versions, periodic) {
        tracing::debug!(
            kb = %kb, trigger,
            rows = stats.rows, fragments = stats.fragments,
            small_fragments = stats.small_fragments, versions = stats.versions,
            "auto-compact: dataset healthy, skipping"
        );
        return;
    }
    if let Some(last) = futile {
        let elapsed = last.ended.elapsed();
        if futile_backoff_skip(last, stats.fragments, elapsed) {
            tracing::debug!(
                kb = %kb,
                trigger,
                elapsed_ms = elapsed.as_millis() as u64,
                fragments = stats.fragments,
                last_fragments = last.fragments,
                "auto-compact: skipping, the last pass merged nothing",
            );
            return;
        }
    }
    if let Some(last) = storage.last_compact() {
        let elapsed = last.ended.elapsed();
        if compact_backoff_skip(Some(last.duration), elapsed) {
            tracing::debug!(
                kb = %kb,
                trigger,
                elapsed_ms = elapsed.as_millis() as u64,
                last_ms = last.duration.as_millis() as u64,
                backoff_ms = last.duration.saturating_mul(10).as_millis() as u64,
                "auto-compact: skipping, within 10x last pass duration",
            );
            return;
        }
    }
    tracing::info!(
        kb = %kb, trigger,
        rows = stats.rows, fragments = stats.fragments,
        small_fragments = stats.small_fragments, versions = stats.versions,
        "auto-compact: dataset fragmented, optimizing"
    );
    bus.emit(
        "maintenance.compact.started",
        serde_json::json!({
            "kb": kb,
            "trigger": trigger,
            "rows": stats.rows,
            "fragments": stats.fragments,
            "small_fragments": stats.small_fragments,
            "versions": stats.versions,
        }),
    );
    let started = std::time::Instant::now();
    match storage.compact_all().await {
        Ok(out) => {
            *futile = futile_pass(stats.fragments, &out);
            let ms = started.elapsed().as_millis() as u64;
            tracing::info!(
                kb = %kb, trigger, ms,
                fragments_removed = out.fragments_removed,
                fragments_added = out.fragments_added,
                old_versions_removed = out.old_versions_removed,
                "auto-compact: done"
            );
            bus.emit(
                "maintenance.compact.done",
                serde_json::json!({
                    "kb": kb,
                    "trigger": trigger,
                    "ms": ms,
                    "stats": out,
                }),
            );
        }
        Err(e) => {
            tracing::warn!(kb = %kb, trigger, error = %e, "auto-compact failed");
            bus.emit(
                "maintenance.compact.failed",
                serde_json::json!({
                    "kb": kb,
                    "trigger": trigger,
                    "error": e.to_string(),
                }),
            );
        }
    }
}

/// One-shot startup maintenance — per kb, inspect dataset shape and
/// spawn a background `compact_all` when fragmentation or version
/// pile-up cross the thresholds. Bus emits `maintenance.compact.*`
/// envelopes so the TUI EVENTS tab + any `/events?types=maintenance.*`
/// subscriber sees the pass land.
fn spawn_startup_compact(
    handles: Arc<crate::state::KbHandles>,
) -> Vec<tokio::task::JoinHandle<()>> {
    let mut tasks = Vec::new();
    for (kb_name, ctx) in handles.kbs.iter() {
        let bus = ctx.bus.clone();
        let storage = ctx.storage.clone();
        let kb = kb_name.clone();
        // CE — collected + aborted on teardown so a reload doesn't leave a
        // background compaction holding a storage handle (lance compaction
        // is transactional; an abort just doesn't finish that pass).
        tasks.push(tokio::spawn(async move {
            maybe_compact_kb(kb.as_str(), &storage, &bus, false, &mut None).await;
        }));
    }
    tasks
}

/// R3 — resolve the `(history, reading_sections)` retention windows in
/// seconds. Returns `None` when the feature is OFF (no window set), so the
/// caller spawns NOTHING. Pure + handle-free so the spawn decision — "no
/// idle task when the feature is off" — is unit-testable without a daemon.
fn retention_windows(
    retention: &kb_core::config::RetentionSection,
) -> Option<(Option<i64>, Option<i64>)> {
    let history = retention.history_max_age_secs();
    let reading = retention.reading_sections_max_age_secs();
    (history.is_some() || reading.is_some()).then_some((history, reading))
}

/// Period for `[backup] schedule_hours`. `None` and `Some(0)` are unset,
/// so the caller spawns nothing. A positive count is the tick interval;
/// the first tick is [`first_backup_delay`] after boot.
fn backup_schedule_period(backup: &kb_core::config::BackupSection) -> Option<Duration> {
    let hours = backup.schedule_hours.filter(|h| *h > 0)?;
    Some(Duration::from_secs(hours.saturating_mul(3_600)))
}

/// How long after boot the first scheduled backup runs. A config save restarts
/// the daemon, and it must not cost a full export of every kb each time.
///
/// Zero when something is owed: a kb that changed and whose newest scheduled
/// tarball is missing or a period old, or (`remote`) a tarball that never
/// reached the off-host target. Otherwise the time until the next tarball is a
/// period old, and at most a period. A kb nothing has written to since its
/// tarball owes nothing however old that is, or one quiet kb would bring the
/// busy ones' exports back to every restart. Stats the packed files, so it runs
/// on the blocking pool.
fn first_backup_delay(
    paths: &KbPaths,
    kbs: &[KbName],
    period: Duration,
    remote: bool,
    now: std::time::SystemTime,
) -> Duration {
    use kb_core::storage::backup as bk;
    let daemon_scope = bk::daemon_scope_kb(kbs.iter().map(KbName::as_str));
    let mut delay = period;
    for kb in kbs {
        if let Some((path, written)) = bk::newest_scheduled_tarball(&paths.exports, kb.as_str()) {
            if remote && !bk::is_uploaded(&path) {
                return Duration::ZERO;
            }
            // A tarball dated in the future (a clock that was set back) is new.
            let age = now.duration_since(written).unwrap_or_default();
            if age < period {
                delay = delay.min(period - age);
                continue;
            }
        }
        let include_daemon = daemon_scope == Some(kb.as_str());
        if !bk::should_skip_scheduled_backup(paths, kb, include_daemon) {
            return Duration::ZERO;
        }
    }
    delay
}

/// Result of one kb on one schedule tick.
#[derive(Debug)]
enum ScheduledBackup {
    Skipped,
    /// The tarball is on disk and complete. `remote` carries the GC-B4
    /// off-host copy outcome so the caller never reports "backup done"
    /// for a tarball that is still only on this box:
    /// * `None` — `[backup] remote_cmd`/`remote_dest` are not both set,
    ///   so nothing was attempted (the default, opt-in feature).
    /// * `Some(Ok)` — the copy ran and exited 0.
    /// * `Some(Failed{..})` — the copy was attempted and did NOT land.
    Written {
        path: std::path::PathBuf,
        remote: Option<kb_core::storage::backup::RemoteCopyOutcome>,
    },
    /// Nothing was re-packed (no source changed), but the newest tarball
    /// had never reached the off-host target — a previous copy failed or
    /// the target was configured later — so the copy of that EXISTING
    /// tarball was attempted again.
    Retried {
        path: std::path::PathBuf,
        remote: Option<kb_core::storage::backup::RemoteCopyOutcome>,
    },
}

/// Short bus/log token for the off-host copy outcome. `"failed"` must
/// never be rendered as a success to a subscriber that reads only the
/// payload (the TUI EVENTS tab does).
fn remote_status(remote: Option<&kb_core::storage::backup::RemoteCopyOutcome>) -> &'static str {
    match remote {
        None => "unset",
        Some(kb_core::storage::backup::RemoteCopyOutcome::Ok) => "ok",
        Some(kb_core::storage::backup::RemoteCopyOutcome::Failed { .. }) => "failed",
    }
}

/// One kb on a schedule tick. Skips when none of the sources the tarball
/// packs has changed since that kb's newest export tarball. The writer is
/// in-process (`tar` + `VACUUM INTO`) — this must not exec the `kb` binary,
/// and it does not take a maintenance lock.
///
/// WHY the GC-B4 off-host copy runs HERE, and not only in the `kb backup`
/// CLI verb: with `[backup] schedule_hours` + `remote_cmd` + `remote_dest`
/// all set, `kb config validate` is clean and `kb doctor` reports
/// `backup-age: PASS` (it reads only `<state>/exports/`), yet nothing ever
/// left the host — a daily local tarball sitting beside the live state it
/// protects, sharing every SPOF with it (disk failure, host loss, one
/// `rm -rf` of the state dir). docs/self-host.md:667 "Backups must leave
/// the box" was simply untrue for the scheduled path. The copy is spawned
/// on the blocking pool because `run_remote_copy` is a blocking
/// `Command::output()` and must never stall a runtime worker.
async fn backup_one_kb(
    paths: &kb_core::paths::KbPaths,
    kb: &KbName,
    backup: &kb_core::config::BackupSection,
    include_daemon: bool,
) -> Result<ScheduledBackup> {
    use kb_core::storage::backup as bk;
    // The stat walk (up to 20 000 entries per kb) is blocking IO.
    let skip = {
        let paths = paths.clone();
        let kb = kb.clone();
        tokio::task::spawn_blocking(move || {
            bk::should_skip_scheduled_backup(&paths, &kb, include_daemon)
        })
        .await
        .map_err(|e| anyhow::anyhow!("backup skip probe did not complete: {e}"))?
    };
    if skip {
        // Quiet kb. The skip predicate is local-only, so a tarball whose
        // upload failed is its own "nothing changed" anchor; without this
        // the copy was never attempted again. Retry the existing tarball.
        if backup.is_configured() {
            if let Some((path, _)) = bk::newest_scheduled_tarball(&paths.exports, kb.as_str()) {
                if !bk::is_uploaded(&path) {
                    let remote = off_host_copy(backup, &path).await;
                    return Ok(ScheduledBackup::Retried { path, remote });
                }
            }
        }
        return Ok(ScheduledBackup::Skipped);
    }
    let path = bk::write_kb_export_with(
        paths,
        kb,
        &bk::ExportOptions {
            include_daemon,
            out: None,
        },
    )
    .await
    .with_context(|| format!("export tarball for {kb}"))?;
    let remote = off_host_copy(backup, &path).await;
    // Retention: the exports dir shares a volume with the live state, so an
    // unpruned schedule ends in a full disk.
    let keep = backup.keep_exports_count() as usize;
    if keep > 0 {
        let exports = paths.exports.clone();
        let kb_str = kb.as_str().to_string();
        match tokio::task::spawn_blocking(move || {
            bk::prune_scheduled_exports(&exports, &kb_str, keep)
        })
        .await
        {
            Ok(removed) if !removed.is_empty() => {
                tracing::info!(kb = %kb, removed = removed.len(), keep, "backup schedule: pruned old export tarballs");
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(kb = %kb, error = %e, "backup schedule: export pruning did not complete")
            }
        }
    }
    Ok(ScheduledBackup::Written { path, remote })
}

/// Copy `tarball` off-host when `[backup]` is fully configured (`None`
/// otherwise — an unconfigured daemon must not pay a blocking-pool spawn
/// per kb per tick for a guaranteed no-op). `{dest}` is made specific to
/// this tarball ([`BackupSection::for_tarball`]) so kbs never overwrite
/// one another's object, and a successful copy is recorded
/// (`mark_uploaded`) so a failed one is retried on the next tick.
async fn off_host_copy(
    backup: &kb_core::config::BackupSection,
    tarball: &std::path::Path,
) -> Option<kb_core::storage::backup::RemoteCopyOutcome> {
    use kb_core::storage::backup as bk;
    if !backup.is_configured() {
        return None;
    }
    let cfg = backup.for_tarball(tarball);
    let tarball = tarball.to_path_buf();
    match tokio::task::spawn_blocking(move || {
        let outcome = bk::run_remote_copy(&cfg, &tarball);
        if matches!(outcome, Some(bk::RemoteCopyOutcome::Ok)) {
            if let Err(e) = bk::mark_uploaded(&tarball) {
                tracing::warn!(error = %e, "backup: could not record the off-host copy; it will be retried");
            }
        }
        outcome
    })
    .await
    {
        Ok(outcome) => outcome,
        // A panicked or cancelled copy task is a copy that did not land,
        // NOT a failed backup: the tarball is complete on its own.
        Err(e) => Some(bk::RemoteCopyOutcome::Failed {
            message: format!("off-host copy task did not complete: {e}"),
        }),
    }
}

/// Periodic export task, first run after [`first_backup_delay`]. `None` when
/// `[backup] schedule_hours` is unset, so an unconfigured daemon pays nothing.
/// Watches the shutdown watch and is joined in `teardown_tasks`, so an in-process config reload
/// can't leak it. Does not warn about a missing `remote_cmd` — config load
/// already does.
fn spawn_backup_schedule(
    handles: Arc<crate::state::KbHandles>,
    backup: &kb_core::config::BackupSection,
) -> Option<tokio::task::JoinHandle<()>> {
    use tokio::time::{interval_at, MissedTickBehavior};
    let period = backup_schedule_period(backup)?;
    // The spawned future is 'static, so it must OWN the `[backup]` section
    // it copies off-host with, not borrow the caller's config.
    let backup = backup.clone();
    let mut shutdown = handles.shutdown.subscribe();
    tracing::info!(
        schedule_hours = ?backup.schedule_hours,
        "backup schedule enabled"
    );
    Some(tokio::spawn(async move {
        let names: Vec<KbName> = handles.kbs.keys().cloned().collect();
        let delay = {
            let paths = handles.paths.clone();
            let names = names.clone();
            let remote = backup.is_configured();
            tokio::task::spawn_blocking(move || {
                let now = std::time::SystemTime::now();
                first_backup_delay(&paths, &names, period, remote, now)
            })
            .await
            // Unknown: back up now rather than a period late.
            .unwrap_or_default()
        };
        // Skip missed ticks so a slow export doesn't burst into another.
        let mut ticker = interval_at(tokio::time::Instant::now() + delay, period);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = ticker.tick() => {}
            }
            let daemon_scope =
                kb_core::storage::backup::daemon_scope_kb(names.iter().map(KbName::as_str));
            for kb_name in names.iter() {
                if *shutdown.borrow() {
                    return;
                }
                // Daemon-scope state (slates, daemon JSON) rides in ONE
                // kb's tarball: the first in name order.
                match backup_one_kb(
                    &handles.paths,
                    kb_name,
                    &backup,
                    daemon_scope == Some(kb_name.as_str()),
                )
                .await
                {
                    Ok(ScheduledBackup::Skipped) => {
                        tracing::debug!(
                            kb = %kb_name,
                            "backup schedule: no packed source changed since the newest tarball, skipped"
                        );
                    }
                    Ok(
                        ScheduledBackup::Written { path, remote }
                        | ScheduledBackup::Retried { path, remote },
                    ) => {
                        let status = remote_status(remote.as_ref());
                        // Log level tracks the OFF-HOST outcome, not the
                        // local write: a tarball whose upload failed is the
                        // one case an operator must not read as a completed
                        // backup, and `tracing::error!` is what surfaces in
                        // the daemon log tail / journal.
                        let copy_error =
                            if let Some(kb_core::storage::backup::RemoteCopyOutcome::Failed {
                                message,
                            }) = &remote
                            {
                                Some(message.as_str())
                            } else {
                                None
                            };
                        if let Some(message) = copy_error {
                            tracing::error!(
                                kb = %kb_name,
                                path = %path.display(),
                                dest = %backup.remote_dest.as_deref().unwrap_or(""),
                                error = %message,
                                "backup schedule: wrote the local tarball but the off-host copy \
                                 FAILED — this backup has NOT left the box"
                            );
                        } else {
                            tracing::info!(
                                kb = %kb_name,
                                path = %path.display(),
                                remote = status,
                                "backup schedule: export tarball ready"
                            );
                        }
                        handles.bus.emit(
                            "maintenance.backup.written",
                            // The payload is built by the function the schema
                            // route's test checks against the declared keys, so
                            // the emitter and the declaration cannot drift. The
                            // `remote` key is load-bearing: without it a
                            // subscriber cannot tell a local-only write from a
                            // copy that actually reached the remote target.
                            routes::schema::backup_written_payload(kb_name.as_str(), &path, status),
                        );
                    }
                    Err(e) => {
                        tracing::warn!(
                            kb = %kb_name,
                            error = %e,
                            "backup schedule: export failed"
                        );
                    }
                }
            }
        }
    }))
}

/// Store a finished reconcile pass for `/api/stats`.
///
/// Warns when a pass starts to hold deletes back, and not again until the hold
/// has ended: it can last for days of one-minute passes, and `kb status` shows
/// it meanwhile.
pub(crate) fn record_reconcile(
    kb: &kb_core::types::KbName,
    source: &std::path::Path,
    last: &Mutex<Option<kb_core::indexer::ReconcileSummary>>,
    summary: kb_core::indexer::ReconcileSummary,
) {
    let before = last
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .replace(summary)
        .and_then(|s| s.held_by);
    if let (None, Some(lost)) = (before, summary.held_by) {
        tracing::warn!(
            kb = %kb,
            source = %source.display(),
            reason = lost.as_str(),
            rows_held = summary.rows_held,
            "files are missing in a way that does not look like deleting (is a disk not mounted, \
             was a folder renamed?), so their documents are kept until every file is back; if they \
             were deleted on purpose, run `kb reindex --kb {kb} --accept-deletes`, which deletes \
             the documents with their comments and reading history (the source folder must exist)",
        );
    }
}

/// R3 — daemon-wide opt-in retention prune. One background task that wakes
/// once at boot and then daily, and for every kb deletes `history` +
/// `reading_sections` rows older than the configured day windows. Returns
/// `None` (spawning nothing) when `[retention]` sets no window, so an
/// unconfigured daemon pays nothing.
///
/// Watches the shutdown watch + is joined in `teardown_tasks`, so an
/// in-process config reload (CE) can't leak it. History pruning is
/// invariant #8's documented retention exception — a delete of OLD rows,
/// never an edit; the task does NOT touch the R2-cascade tables (those are
/// pruned per-artifact on delete, not by age).
fn spawn_retention_prune(
    handles: Arc<crate::state::KbHandles>,
    retention: &kb_core::config::RetentionSection,
) -> Option<tokio::task::JoinHandle<()>> {
    use tokio::time::{interval, Duration};
    let (history_secs, reading_secs) = retention_windows(retention)?;
    let period = Duration::from_secs(kb_core::config::RetentionSection::PRUNE_INTERVAL_SECS);
    let mut shutdown = handles.shutdown.subscribe();
    tracing::info!(
        history_days = ?retention.history_days,
        reading_sections_days = ?retention.reading_sections_days,
        "retention prune enabled"
    );
    Some(tokio::spawn(async move {
        // `interval` fires its first tick immediately → one prune at boot,
        // then once per period.
        let mut ticker = interval(period);
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = ticker.tick() => {}
            }
            let now = chrono::Utc::now().timestamp();
            for (kb_name, ctx) in handles.kbs.iter() {
                match ctx
                    .storage
                    .retention_prune(now, history_secs, reading_secs)
                    .await
                {
                    Ok(0) => {}
                    Ok(n) => {
                        tracing::info!(
                            kb = %kb_name.as_str(),
                            deleted = n,
                            "retention: pruned old history/reading rows"
                        );
                        ctx.bus.emit(
                            "maintenance.retention.pruned",
                            serde_json::json!({ "kb": kb_name.as_str(), "deleted": n }),
                        );
                    }
                    Err(e) => {
                        tracing::warn!(kb = %kb_name.as_str(), error = %e, "retention prune failed");
                    }
                }
            }
        }
    }))
}

/// L2 — daemon log-file retention. One background task that wakes once at
/// boot and then daily, deleting `<state>/log/kb.ndjson.*` files whose
/// mtime is older than `[server] log_retention_days` (validated ≥ 1;
/// default 14). ALWAYS spawned — unlike the R3 `[retention]` windows
/// (user data, opt-in) the logs are the daemon's own diagnostics and the
/// daily-rolled ndjson layer grows forever otherwise (the L1 disk-fill
/// risk). Deleting whole aged files is prune-not-edit, in the spirit of
/// invariant #8's retention exception. Watches the shutdown watch + is
/// joined in `teardown_tasks`, so an in-process config reload can't leak
/// it (and a reload picks up an edited window).
fn spawn_log_retention_prune(
    handles: Arc<crate::state::KbHandles>,
    retention_days: u32,
) -> tokio::task::JoinHandle<()> {
    use tokio::time::interval;
    let period = Duration::from_secs(kb_core::config::RetentionSection::PRUNE_INTERVAL_SECS);
    let max_age = std::time::Duration::from_secs(u64::from(retention_days.max(1)) * 86_400);
    let log_dir = handles.paths.log.clone();
    let mut shutdown = handles.shutdown.subscribe();
    tokio::spawn(async move {
        // `interval` fires its first tick immediately → one sweep at boot,
        // then once per period.
        let mut ticker = interval(period);
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = ticker.tick() => {}
            }
            let Some(cutoff) = std::time::SystemTime::now().checked_sub(max_age) else {
                continue; // clock predates the window — nothing can be older
            };
            // Sync fs walk + unlinks — keep them off the async workers.
            let dir = log_dir.clone();
            let pruned = tokio::task::spawn_blocking(move || {
                kb_core::tracing_init::prune_logs_older_than(&dir, cutoff)
            })
            .await;
            match pruned {
                Ok(Ok(0)) => {}
                Ok(Ok(n)) => {
                    tracing::info!(
                        deleted = n,
                        dir = %log_dir.display(),
                        retention_days,
                        "log retention: pruned aged ndjson log files"
                    );
                    handles.bus.emit(
                        "maintenance.logs.pruned",
                        serde_json::json!({ "deleted": n }),
                    );
                }
                Ok(Err(e)) => {
                    tracing::warn!(error = %e, dir = %log_dir.display(), "log retention sweep failed");
                }
                Err(e) => {
                    tracing::warn!(error = %e, "log retention sweep task failed to run");
                }
            }
        }
    })
}

/// Future that resolves on SIGINT or SIGTERM (or, on non-unix, just
/// Ctrl-C). axum's `with_graceful_shutdown` awaits this; once it
/// completes, axum stops accepting new connections and waits for
/// in-flight ones to finish. Before returning it flips the `shutdown`
/// watch to `true`, which ends every `/api/events` SSE stream so the
/// drain isn't blocked by a subscription that never finishes on its own.
async fn shutdown_signal(
    shutdown_tx: tokio::sync::watch::Sender<bool>,
    terminate_flag: Arc<std::sync::atomic::AtomicBool>,
) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    // CE — also complete when the watch is flipped externally (the
    // `/api/shutdown` route or `PUT /api/config`'s restart). Those callers
    // flip the watch directly + set their own outcome flags, so we must
    // NOT re-send and must NOT mark `terminate` (a config restart is not a
    // stop). Without this arm, `with_graceful_shutdown` would ignore the
    // watch and the drain would only fire via the deadline backstop.
    let mut external = shutdown_tx.subscribe();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
        _ = external.wait_for(|&d| d) => return,
    }
    // A genuine OS-signal stop: mark `terminate` so the boot loop exits
    // (rather than restarts), then flip the watch (ends SSE streams +
    // starts the drain clock).
    terminate_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    tracing::info!(
        grace_secs = GRACEFUL_DRAIN_SECS,
        "shutdown signal received; closing event streams + draining inflight requests"
    );
    // Ignore the error: a missing receiver just means nothing is listening
    // (no open SSE streams, no backstop yet) — the drain still proceeds.
    let _ = shutdown_tx.send(true);
}

/// Same as `serve_with_paths`, but binds to a kernel-assigned port
/// (`127.0.0.1:0`). Returns the bound address + a future that runs the
/// server. For tests; defaults to `spa_dist = None` (parent-origin
/// requests get the SPA-unavailable 404). Use
/// `serve_on_random_port_with_paths_and_spa` to wire a real dist.
pub async fn serve_on_random_port_with_paths(
    config: KbConfig,
    paths: KbPaths,
) -> Result<(std::net::SocketAddr, tokio::task::JoinHandle<Result<()>>)> {
    serve_on_random_port_with_paths_and_spa(config, paths, None).await
}

/// `serve_on_random_port_with_paths` variant taking an explicit SPA dist
/// path. Tests that exercise the SPA fallback (D2+) point this at a
/// fixture directory containing index.html and any test assets.
pub async fn serve_on_random_port_with_paths_and_spa(
    config: KbConfig,
    paths: KbPaths,
    spa_dist: Option<std::path::PathBuf>,
) -> Result<(std::net::SocketAddr, tokio::task::JoinHandle<Result<()>>)> {
    let (addr, task, _) = serve_fixture(config, paths, spa_dist, Vec::new()).await?;
    Ok((addr, task))
}

/// `serve_on_random_port_with_paths` that also hands out the state, for a test
/// that runs a background task itself, at times of its own.
pub async fn serve_on_random_port_with_handles(
    config: KbConfig,
    paths: KbPaths,
) -> Result<(
    std::net::SocketAddr,
    tokio::task::JoinHandle<Result<()>>,
    Arc<KbHandles>,
)> {
    serve_fixture(config, paths, None, Vec::new()).await
}

/// `serve_on_random_port_with_paths` that also runs the boot sweep of the
/// terminals (OMPATTEST), at `tries` after the boot. The other fixtures do
/// not sweep: their tests count the runner's requests and decide themselves
/// when a session is bound, and a sweep would race both.
pub async fn serve_on_random_port_with_boot_sweep(
    config: KbConfig,
    paths: KbPaths,
    tries: Vec<std::time::Duration>,
) -> Result<(std::net::SocketAddr, tokio::task::JoinHandle<Result<()>>)> {
    let (addr, task, _) = serve_fixture(config, paths, None, tries).await?;
    Ok((addr, task))
}

async fn serve_fixture(
    config: KbConfig,
    paths: KbPaths,
    spa_dist: Option<std::path::PathBuf>,
    sweep_tries: Vec<std::time::Duration>,
) -> Result<(
    std::net::SocketAddr,
    tokio::task::JoinHandle<Result<()>>,
    Arc<KbHandles>,
)> {
    let paths = Arc::new(paths);
    paths.ensure_dirs().context("create state dirs")?;

    let started_at = chrono::Utc::now();
    let mut auth = crate::state::AuthConfig::load(&paths.token_file())
        .with_context(|| format!("read {}", paths.token_file().display()))?;
    // v0.34 Y1 — multi-user token registry + identity ladder config.
    auth.tokens = crate::state::AuthConfig::load_tokens_registry(&paths.tokens_file());
    auth.operator = config.identity.operator.clone();
    auth.identity_header = config.identity.header.to_ascii_lowercase();
    // v0.7.1 C1 — see `serve_with_paths`; same shared trusted-proxy Arc.
    let (trusted_proxies, proxy_resolver) =
        crate::state::TrustedProxies::boot(&config.server.trusted_proxies).await;
    auth.trusted_proxies = trusted_proxies.clone();
    let rate_limits = crate::state::RateLimits::from_section(config.server.rate_limit.as_ref());
    let origin =
        crate::state::OriginConfig::from_server_section(&config.server, trusted_proxies.clone())
            .with_reader(&config.reader)
            .with_guest_config(&config);
    let mut handles = KbHandles::new(paths.daemon_name.clone(), paths.clone(), started_at)
        .with_ui(config.ui.clone())
        .with_spa_dist(spa_dist)
        .with_auth(auth)
        .with_rate_limits(rate_limits)
        .with_origin(origin)
        .with_share(config.share.clone())
        .with_metrics(
            config.server.metrics,
            config.kb.keys().map(|k| k.as_str().to_string()),
        )
        .with_usage_counts(config.server.usage_counts)
        // CE — populate config so /api/config GET/PUT tests work against the
        // random-port helper; config_path points at the rooted temp dir.
        .with_config(config.clone(), paths.config_file());

    install_corpus_mounts(&config);
    install_project_registry(&config);

    let embedders = make_embedders(&config, &paths)?;
    // CE — test helper detaches the per-kb tasks (no restart loop); the
    // server task is aborted by the caller at test end.
    drop(bring_up_kbs(&config, &paths, &embedders, &mut handles).await?);
    // A test wants its (fake) model from the first request on, so here they
    // are loaded before the server answers.
    for embedder in embedders.values() {
        let embedder = embedder.clone();
        tokio::task::spawn_blocking(move || {
            embedder.lock().unwrap_or_else(|e| e.into_inner()).start()
        })
        .await??;
    }
    for model in memory_models(&config) {
        warm_memory_model(model, &embedders, &handles.embed_cache).await;
    }

    let handles = Arc::new(handles);
    // SW1 — run the 1Hz metrics ticker in the test fixture too, so
    // integration tests see the same `metrics.tick` stream (incl. the
    // `sse_subscribers` gauge) a production daemon emits. Detached like
    // the serve task below; it exits with the process.
    drop(spawn_metrics_ticker(handles.clone()));
    drop(proxy_resolver.spawn(handles.shutdown.subscribe()));
    // L2 — run the log-retention sweep in the test fixture too (first tick
    // at boot), so integration tests can pin the boot prune. Detached like
    // the ticker above.
    drop(spawn_log_retention_prune(
        handles.clone(),
        config.server.log_retention_days,
    ));
    // DISP42 — the boot expiry of waiting permission requests, here too, so
    // an integration test can pin it. Detached like the tasks above.
    drop(routes::dispatch_perm::spawn_boot_expiry(handles.clone()));
    if !sweep_tries.is_empty() {
        drop(terminal::rebind::spawn_boot_sweep_at(
            handles.clone(),
            sweep_tries,
        ));
    }
    // The links the captures say (WAYS-LINK), read here as in production.
    drop(session_links::spawn_reader(handles.clone()));
    drop(said::spawn_feeder(
        handles.clone(),
        config.sessions.everything_said(),
    ));
    // GHOST1 — the guest surface's two tickers, detached like the tasks above.
    drop(routes::guest::spawn_tasks(handles.clone()));
    drop(terminal::pause_tick::spawn_tasks(handles.clone()));
    drop(terminal::when_done::spawn_task(handles.clone()));
    drop(terminal::asks::spawn_task(handles.clone()));
    drop(terminal::timers::spawn_task(handles.clone()));
    drop(terminal::restart::spawn_task(handles.clone()));
    drop(terminal::idea_queue::spawn_task(handles.clone()));
    // Many tests count what reaches the runner: this one asks when it is woken.
    drop(terminal::clones::spawn_task(handles.clone(), false));
    let app = build_router(handles.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .context("axum::serve")
    });
    Ok((addr, task, handles))
}

/// `serve_on_random_port` reading paths from XDG. For binary entrypoints
/// or tests that want to exercise the production path resolution.
pub async fn serve_on_random_port(
    config: KbConfig,
) -> Result<(std::net::SocketAddr, tokio::task::JoinHandle<Result<()>>)> {
    let paths = build_xdg_paths(&config)?;
    serve_on_random_port_with_paths(config, paths).await
}

fn build_xdg_paths(config: &KbConfig) -> Result<KbPaths> {
    let daemon_name = config
        .daemon
        .name
        .clone()
        .unwrap_or_else(|| "default".to_string());
    KbPaths::new(&daemon_name).context("resolve XDG paths")
}

/// L4 — one-shot backfill: for every memory artifact in this
/// memory-scoped kb that has no V0011 `memory_links_seeded` row,
/// insert the `*` global sentinel + mark seeded. Pre-V0010 artifacts
/// then keep their "visible everywhere" behaviour after the migration
/// — matching today's "all memory corpora recall everywhere" mental
/// model. Idempotent: a fully-seeded kb returns after one listing of its
/// documents with zero writes.
async fn backfill_memory_links_seed(
    kb_name: &KbName,
    storage: &kb_core::storage::StorageHandle,
) -> Result<()> {
    use chrono::Utc;

    // u32::MAX is the "fetch everything" convention used elsewhere
    // (e.g. sessions list). Session transcripts are never seeded (below) and
    // are the one kind of row a memory-scoped corpus holds many of, so they
    // are not listed: this runs at every boot and every config save.
    let docs = storage
        .list_docs_in(u32::MAX, kb_core::storage::lance::RowFilter::Documents)
        .await
        .context("list_docs")?;
    let now = Utc::now().timestamp();
    let mut seeded = 0u64;
    for d in docs {
        // Only user-facing memory artifacts get seeded. `memory-session`
        // transcripts are excluded — they're session captures, not
        // user-level memories, and should only surface in the /sessions
        // view (not in every kb's Related-memories rail). Mirrors the
        // L3 indexer seed gate.
        let is_memory = d
            .kb_category
            .as_deref()
            .is_some_and(|c| c.starts_with("memory-") && c != "memory-session");
        if !is_memory {
            continue;
        }
        if storage
            .memory_links_seeded_has(d.id.clone())
            .await
            .with_context(|| format!("memory_links_seeded_has {}", d.id))?
        {
            continue;
        }
        // Pre-V0010 artifact: force-seed `*`. No explicit kb links
        // (we have no signal for them); the user/UI can add them
        // later. `memory_links_replace` with `linked_kbs = []` +
        // `global = true` writes exactly one row (the `*` sentinel).
        storage
            .memory_links_replace(d.id.clone(), Vec::new(), true, now)
            .await
            .with_context(|| format!("memory_links_replace {}", d.id))?;
        storage
            .memory_links_seeded_mark(d.id.clone(), now)
            .await
            .with_context(|| format!("memory_links_seeded_mark {}", d.id))?;
        seeded += 1;
    }
    if seeded > 0 {
        tracing::info!(kb = %kb_name, seeded, "memory link backfill: marked pre-V0010 memories as global");
    }
    Ok(())
}

// Eight inputs — one over clippy's threshold after CE added the shutdown
// receiver. They're all distinct boot parameters with no natural grouping
// that wouldn't just be a pass-through bag; an internal fn, single caller
// shape, so an allow is cleaner than a synthetic params struct.
/// S3 — build + install the process-global corpus mount table from config.
/// Every `[kb.*]` section contributes `(kb name, source path)`; the indexer's
/// session-capture hook resolves touched-file paths against it so a session
/// captured in `[kb.sessions]` links to the artifact it edited in another kb.
/// `[host_paths]` rides along, so a transcript written on the host resolves in
/// a daemon that sees the same folder under a mount path.
/// Idempotent; re-run on a config-reload restart.
fn install_corpus_mounts(config: &kb_core::config::KbConfig) {
    let mounts = config
        .kb
        .iter()
        .map(|(name, sec)| kb_core::sessions::CorpusMount {
            kb: name.as_str().to_string(),
            source_root: sec.path.clone(),
            host_roots: kb_core::sessions::host_roots_for(&sec.path, &config.host_paths),
        })
        .collect();
    kb_core::sessions::set_corpus_mounts(mounts);
}

/// W3.A — build + install the process-global `[projects.*]` registry from
/// config (designs/projects.md P3), the `install_corpus_mounts` sibling.
/// `config.projects` is a `BTreeMap` so install order is the id's sort order
/// — deterministic, matching `[kb.*]`'s own convention, though not
/// necessarily the TOML file's literal declaration order (see
/// `kb_core::sessions::projects` module doc). Idempotent; re-run on a
/// config-reload restart.
fn install_project_registry(config: &kb_core::config::KbConfig) {
    let defs = config
        .projects
        .iter()
        .map(|(id, sec)| kb_core::sessions::ProjectDef {
            id: id.clone(),
            label: sec.label.clone().unwrap_or_else(|| id.clone()),
            roots: sec.roots.clone(),
            kb: sec.kb.clone(),
            code_url: sec.code_url.clone(),
            code_repo: sec.code_repo.clone(),
            corpora: sec.corpora.clone(),
            public: sec.public,
        })
        .collect();
    kb_core::sessions::set_project_registry(defs);
}

/// The embedder of each model in use, by model name. All kbs that resolve to
/// one model share ONE `kb-embedder` subprocess (clones of one
/// `Arc<Mutex<Embedder>>`) — the per-model, not per-kb, RAM fix (~20×bge-large
/// → 1×bge-large). The subprocess is kb-agnostic (just `--model`/`--cache`) and
/// accessed behind a mutex, so concurrent kbs' embed calls serialise safely
/// through it. On shutdown the last clone stops the subprocess, after
/// `teardown_tasks` joined the indexers.
type Embedders = std::collections::HashMap<&'static str, Arc<Mutex<Embedder>>>;

/// The model `kb_section` embeds with; `None` = no embedder (tests).
fn model_of(
    config: &KbConfig,
    kb_section: &kb_core::config::KbSection,
) -> Option<&'static kb_core::embed::ModelInfo> {
    config
        .resolved_embedding_model(kb_section)
        .and_then(kb_core::embed::model_info)
}

/// One embedder for each model the kbs use. None is started.
fn make_embedders(config: &KbConfig, paths: &KbPaths) -> Result<Embedders> {
    let mut embedders = Embedders::new();
    for kb_section in config.kb.values() {
        let Some(model) = model_of(config, kb_section) else {
            continue;
        };
        if embedders.contains_key(model.name) {
            continue;
        }
        let embedder = Arc::new(Mutex::new(Embedder::deferred_ipc(
            model.name,
            models_cache_dir(&paths.cache),
            config.indexer.resolved_indexer_nice(),
        )?));
        // Both names are read without the lock from here on; the thread that
        // loads the model holds it for as long as that takes.
        crate::embed_cache::embedder_model_name(&embedder);
        kb_core::indexer::embedder_identity(&embedder);
        embedders.insert(model.name, embedder);
    }
    Ok(embedders)
}

/// The models the kbs embed with, the one most kbs use first.
fn models_by_use(config: &KbConfig) -> Vec<&'static str> {
    let mut uses = std::collections::BTreeMap::<&'static str, usize>::new();
    for model in config.kb.values().filter_map(|kb| model_of(config, kb)) {
        *uses.entry(model.name).or_default() += 1;
    }
    let mut models: Vec<_> = uses.into_iter().collect();
    // Stable: models used alike stay in the order of their names.
    models.sort_by_key(|&(_, kbs)| std::cmp::Reverse(kbs));
    models.into_iter().map(|(model, _)| model).collect()
}

/// What each model is asked once, right after it is loaded.
const FIRST_QUESTION: &str = "test";

/// How long a model is waited for before the next one is loaded beside it: one
/// that hangs takes minutes to fail, and must not keep the others from a search.
const MODEL_TURN: Duration = Duration::from_secs(120);

/// Load the models one after the other, the one most kbs use first, and ask
/// each a first question. A start alone is not enough: the subprocess says it
/// is ready once its model file is open, and the weights of a large one are
/// read from the disk by the first question, which took seconds. Until that
/// question is answered a search is answered by keyword and does not wait.
///
/// This takes no memory that the first search would not take anyway, and it
/// fetches nothing that a start would not. The reranker is not here: it is off
/// unless a kb names one, and is loaded when that kb is opened.
///
/// A model that does not load leaves its kbs on keyword search and is not asked
/// anything; the metrics ticker goes on trying, less and less often. The threads
/// are plain ones because the runtime does not end before its own blocking
/// threads have. The returned task also warms the memory queries of each model
/// that answered. It ends with `shutdown` and starts no further model then.
fn start_embedders(
    config: &KbConfig,
    embedders: &Embedders,
    embed_cache: &Arc<crate::embed_cache::QueryEmbedCache>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    let (answered, mut ready) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
    let stop = shutdown.clone();
    // All of them count as loading from now on, also those that wait.
    let loads: Vec<_> = models_by_use(config)
        .into_iter()
        .filter_map(move |model| {
            let embedder = embedders.get(model)?.clone();
            let loading = embed_cache.model_starts(model);
            let (answered, stop) = (answered.clone(), stop.clone());
            Some(move || {
                if load_and_ask(model, &embedder, loading, &stop) {
                    let _ = answered.send(model);
                }
            })
        })
        .collect();
    let of_memories = memory_models(config);
    let (embedders, embed_cache) = (embedders.clone(), embed_cache.clone());
    tokio::spawn(async move {
        let warm = async {
            while let Some(model) = ready.recv().await {
                if of_memories.contains(model) {
                    warm_memory_model(model, &embedders, &embed_cache).await;
                }
            }
        };
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|&d| d) => {}
            _ = async { tokio::join!(in_turn(loads, MODEL_TURN), warm) } => {}
        }
    })
}

/// Run each of `loads` on a thread of its own, the next one when the one before
/// is done or has had its `turn`.
async fn in_turn(loads: Vec<impl FnOnce() + Send + 'static>, turn: Duration) {
    for load in loads {
        let (over, done) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || {
            load();
            drop(over);
        });
        let _ = tokio::time::timeout(turn, done).await;
    }
}

/// Whether `model` is loaded and answered its first question. `loading` is
/// dropped when that is known.
fn load_and_ask(
    model: &'static str,
    embedder: &Mutex<Embedder>,
    loading: Arc<()>,
    stop: &tokio::sync::watch::Receiver<bool>,
) -> bool {
    let asked = {
        // Every search on this model waits for the thread: an indexer with a
        // long queue lets it in between two batches, as it does a search.
        let _lane = kb_core::embed::QueryLaneGuard::enter(model);
        let mut embedder = embedder.lock().unwrap_or_else(|e| e.into_inner());
        if *stop.borrow() {
            return false;
        }
        let started = embedder.start();
        if *stop.borrow() {
            return false;
        }
        started.map(|()| embedder.embed_one(FIRST_QUESTION).map(drop))
    };
    drop(loading);
    match asked {
        Ok(Ok(())) => {
            tracing::debug!(model, "the embedding model is loaded and answers");
            return true;
        }
        Ok(Err(e)) => tracing::info!(
            model,
            error = %e,
            "the embedding model is loaded but did not answer its first question"
        ),
        Err(e) => tracing::error!(
            model,
            error = %e,
            "the embedding model did not load; search answers by keyword until it does"
        ),
    }
    false
}

/// The models that a memory-scoped kb uses.
fn memory_models(config: &KbConfig) -> std::collections::BTreeSet<&'static str> {
    config
        .kb
        .values()
        .filter(|kb| kb.memory_scope.is_some())
        .filter_map(|kb| model_of(config, kb))
        .map(|model| model.name)
        .collect()
}

/// Pay the first memory-recall embeds now and not on the first
/// `/api/memory/recall`.
async fn warm_memory_model(
    model: &'static str,
    embedders: &Embedders,
    embed_cache: &Arc<crate::embed_cache::QueryEmbedCache>,
) {
    if let Some(embedder) = embedders.get(model) {
        if let Err(e) = crate::embed_cache::warm_memory_query_cache(embed_cache, embedder).await {
            tracing::warn!(model, error = %e, "memory query-cache warm-start failed");
        }
    }
}

/// How many kbs are opened at a time. Opening one is mostly waiting for a few
/// dozen small reads, which a disk serves faster when it can order them.
const OPEN_AT_ONCE: usize = 8;

/// Open every configured kb into `handles`. Returns their background tasks.
async fn bring_up_kbs(
    config: &KbConfig,
    paths: &Arc<KbPaths>,
    embedders: &Embedders,
    handles: &mut KbHandles,
) -> Result<Vec<tokio::task::JoinHandle<()>>> {
    let config = Arc::new(config.clone());
    let places = Arc::new(tokio::sync::Semaphore::new(OPEN_AT_ONCE));
    let mut opening = tokio::task::JoinSet::new();
    for (kb_name, kb_section) in &config.kb {
        if let Some(name) = kb_section.embedding_model.as_deref() {
            if kb_core::embed::model_info(name).is_none() {
                tracing::warn!(
                    kb = %kb_name,
                    model = name,
                    "[kb.{kb_name}] embedding_model is not in SUPPORTED_MODELS; \
                     falling back to [defaults] / registry default"
                );
            }
        }
        let opened = bring_up_kb(
            kb_name.clone(),
            config.clone(),
            model_of(&config, kb_section).and_then(|m| embedders.get(m.name).cloned()),
            paths.clone(),
            handles.bus.clone(),
            handles.pipeline.clone(),
            handles.shutdown.subscribe(),
            handles.review_lock_for(kb_name),
            handles.operator_user().to_string(),
        );
        let (kb_name, places) = (kb_name.clone(), places.clone());
        opening.spawn(async move {
            let _place = places.acquire_owned().await;
            let opened = opened
                .await
                .with_context(|| format!("bring up kb {kb_name}"))?;
            anyhow::Ok((kb_name, opened))
        });
    }

    let mut tasks = Vec::new();
    let mut failed = None;
    while let Some(joined) = opening.join_next().await {
        match joined.context("open a kb").and_then(|opened| opened) {
            Ok((kb_name, (context, kb_tasks))) => {
                tasks.extend(kb_tasks);
                handles.insert(kb_name, context);
            }
            // The others finish opening: only then are all their tasks known.
            Err(e) => failed = failed.or(Some(e)),
        }
    }
    let Some(e) = failed else {
        return Ok(tasks);
    };
    // G3 — a kb failed to boot. The already-spawned tasks of the others
    // (watchers / indexers / reconcilers) must be aborted + joined before we
    // return: dropping their JoinHandles would only detach them, leaking them
    // plus the shared-embedder clones they hold — and the indexer's
    // EventBus-sender clone keeps the bus open (the reference cycle invariant
    // #13 calls out). Aborting releases those clones; returning then drops the
    // inserted KbContexts so the storage actors + embedder subprocesses
    // terminate cleanly. (Bind happened before any spawn, so the listener
    // isn't leaked either.)
    for t in &tasks {
        t.abort();
    }
    for t in tasks {
        let _ = t.await;
    }
    Err(e)
}

#[allow(clippy::too_many_arguments)]
async fn bring_up_kb(
    kb_name: KbName,
    config: Arc<KbConfig>,
    // Shared with every kb on the same model. It may still have to load.
    embedder: Option<Arc<Mutex<Embedder>>>,
    paths: Arc<KbPaths>,
    bus: Arc<EventBus>,
    pipeline: Arc<kb_core::metrics::PipelineMetrics>,
    shutdown_rx: tokio::sync::watch::Receiver<bool>,
    // R2 — the kb's shared per-kb comment lock (same instance the comment
    // routes use), handed to the indexer so its delete cascade can reap the
    // `.review` sidecar + attachments under it (invariants #6 / #18).
    review_lock: Arc<tokio::sync::Mutex<()>>,
    // Who the rows written before there were users belong to.
    operator: String,
) -> Result<(KbContext, Vec<tokio::task::JoinHandle<()>>)> {
    use kb_core::ids::SourceSlug;

    let kb_name = &kb_name;
    let kb_section = &config.kb[kb_name];
    let indexer_section = &config.indexer;
    // Daemon-wide lance tuning (`[storage]` in kb.toml): cache caps + the
    // search-index rebuild throttle, resolved here and handed to
    // `Storage::open_with_options` via the actor.
    let storage_section = &config.storage;
    // X1 — the kb's resolved indexable-extension map (per-kb → `[indexer]` →
    // built-in default). Installed on the ingest sink (walk/watcher/reconcile
    // gates) AND handed to the indexer (parse dispatch).
    let ext_map = config.resolved_extension_map(kb_section);

    // CE — handles for the per-kb background tasks (indexer, reconciler,
    // history ring). Returned so the serve loop can join them on
    // shutdown/reload before dropping the kb's storage + embedder; each
    // task also watches `shutdown_rx` so it actually exits.
    let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();

    let lance_path = paths.kb_lance(kb_name);
    let sqlite_path = paths.kb_sqlite(kb_name);

    // Bake-off A1/B1: resolve the kb's configured embedding-model dim
    // (None when no `embedding_model` is configured — the daemon still
    // opens the dataset but won't enforce a width). `Storage::open`
    // uses this to detect a dim mismatch between disk and config, and
    // surfaces it as `Error::Config`. The error bubbles up from this
    // fn; the caller sees it via the `KbContext` `Result` and the
    // failing kb is skipped while siblings come up.
    //
    // D2 — `model_of` is the three-layer resolver
    // (`KbConfig::resolved_embedding_model`). It names a registered model
    // unless `disable_embedder_fallback` is set (tests).
    let model = model_of(&config, kb_section);
    let config_dim = model.map(|m| m.dim as i32);
    let lance_options = kb_core::storage::lance::LanceOptions {
        index_cache_mb: storage_section.resolved_lance_index_cache_mb(),
        metadata_cache_mb: storage_section.resolved_lance_metadata_cache_mb(),
        index_rebuild_min_secs: storage_section.resolved_index_rebuild_min_secs(),
    };
    let storage = StorageActor::spawn_with_metrics(
        lance_path,
        sqlite_path,
        config_dim,
        pipeline.clone(),
        lance_options,
    )
    .await?;
    storage
        .set_records_reading(kb_section.reading_progress_enabled())
        .await?;

    // v0.34 Y1 — marker-gated identity backfill (empty-user history +
    // legacy list overrides → operator). Idempotent; every boot is fine.
    match storage
        .identity_backfill(operator.clone(), chrono::Utc::now().timestamp())
        .await
    {
        Ok(n) if n > 0 => {
            tracing::info!(
                kb = %kb_name,
                rows = n,
                operator = %operator,
                "identity backfill stamped operator on pre-multi-user rows"
            );
        }
        Ok(_) => {}
        Err(e) => {
            tracing::warn!(kb = %kb_name, error = %e, "identity_backfill failed");
        }
    }

    // v0.33 X2 — bring-up seed for `doc_first_seen`. When the table is empty
    // and the corpus already has lance rows (upgrade path), seed every id
    // with coalesce(created_unix, mtime_unix, indexed_at_unix) so the
    // existing created-sort order is preserved. Fresh corpora stay empty
    // until the indexer success tail writes true first-index times.
    // Non-fatal: a seed failure only means first_indexed_unix is absent
    // until the next reindex pass fills rows one-by-one.
    match storage.first_seen_is_empty().await {
        Ok(true) => match storage.list_first_seen_seed_rows().await {
            Ok(rows) if !rows.is_empty() => {
                let seed: Vec<(String, i64)> = rows
                    .into_iter()
                    .filter_map(|(id, created, mtime, indexed)| {
                        kb_core::storage::sqlite::Db::first_seen_coalesce_ts(
                            created, mtime, indexed,
                        )
                        .map(|ts| (id, ts))
                    })
                    .collect();
                match storage.first_seen_seed(seed).await {
                    Ok(n) if n > 0 => {
                        tracing::info!(
                            kb = %kb_name,
                            seeded = n,
                            "doc_first_seen bring-up seed completed"
                        );
                    }
                    Ok(_) => {}
                    Err(e) => {
                        tracing::warn!(
                            kb = %kb_name,
                            error = %e,
                            "doc_first_seen bring-up seed failed (non-fatal)"
                        );
                    }
                }
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(
                    kb = %kb_name,
                    error = %e,
                    "list_first_seen_seed_rows failed (non-fatal)"
                );
            }
        },
        Ok(false) => {}
        Err(e) => {
            tracing::warn!(
                kb = %kb_name,
                error = %e,
                "first_seen_is_empty failed (non-fatal)"
            );
        }
    }

    // v0.7.1 H5 — `bus` is the single daemon-wide EventBus, shared by
    // every kb (not a fresh per-kb bus). The watcher + indexer below
    // tag every envelope with `kb`, and the indexer + history task
    // filter on it, so one bus carries all kbs with a single
    // monotonic id space.

    let source_path = kb_section
        .path
        .canonicalize()
        .unwrap_or_else(|_| kb_section.path.clone());
    let source_slug = SourceSlug::from_path(&source_path);
    // Track V — resolve the per-kb versions mode + locate the git repo that
    // owns this corpus (possibly an ancestor of source_path), both once here.
    let versions_mode = kb_section
        .versions
        .as_deref()
        .and_then(|s| {
            let m = kb_core::vcs::VersionsMode::parse(s);
            if m.is_none() {
                tracing::warn!(
                    kb = %kb_name,
                    value = s,
                    "ignoring unknown [kb.*] versions; expected auto|git|index|both|off"
                );
            }
            m
        })
        .unwrap_or_default();
    // GITX — an explicit `git_dir`/`git_prefix` binding wins over the ancestor
    // walk; a misconfigured binding yields NO git (never a silent fallback to
    // the walk, which would point git at the wrong repo).
    let git_binding = match kb_core::vcs::bind_git(
        &source_path,
        kb_section.git_dir.as_deref(),
        kb_section.git_prefix.as_deref(),
    ) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(kb = %kb_name, error = %e, "ignoring [kb.*] git_dir/git_prefix; no git history for this kb");
            None
        }
    };
    let git_bound = kb_section.git_dir.is_some() || kb_section.git_prefix.is_some();
    let git_root = match &git_binding {
        Some(b) => Some(b.root.clone()),
        None if git_bound => None,
        None => kb_core::vcs::find_git_root(&source_path),
    };
    let now = chrono::Utc::now().timestamp();
    storage
        .upsert_source(source_slug.clone(), source_path.clone(), now)
        .await?;

    // FU1 — shared DedupCache for this kb (empty until the indexer task
    // pre-populates from lance). Relocate routes + startup replay rekey
    // through the same Arc so a move does not force a re-embed.
    let dedup = kb_core::indexer::empty_dedup_cache();

    // F3b/F3c — startup replay of incomplete `moves` rows (non-fatal).
    // MUST run BEFORE the watcher + initial reconcile start below so a
    // crash-before-rename intent is abandoned (completed_at set) before any
    // watcher event can be suppressed by moves_suppresses_delete.
    // FU1: pass the shared dedup for uniformity with runtime relocate; the
    // cache is still empty here (indexer has not started), so rekey is a
    // harmless no-op. Lance already holds the post-move ids after a
    // completed rekey; the indexer warms from that snapshot next.
    {
        let replay_ctx = kb_core::relocate::RelocateCtx {
            storage: storage.clone(),
            source_root: source_path.clone(),
            review_dir: paths.kb_review_dir(kb_name),
            review_lock: Some(review_lock.clone()),
            pending: kb_core::relocate::shared_pending(),
            dedup: Some(dedup.clone()),
            extensions: ext_map.clone(),
            skip_patterns: kb_section.skip_patterns.clone(),
            kb: kb_name.clone(),
        };
        match kb_core::relocate::replay_incomplete_moves(&replay_ctx).await {
            Ok(n) if n > 0 => {
                tracing::info!(
                    kb = %kb_name,
                    fixed = n,
                    "moves startup replay completed"
                );
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(
                    kb = %kb_name,
                    error = %e,
                    "moves startup replay failed; continuing boot"
                );
            }
        }
    }

    // D2 — the resolved name + dim are logged here so operators can see at
    // a glance which model each kb is opening (helpful when the [defaults]
    // section is in play and the per-kb section omits the field).
    match model {
        Some(m) => tracing::info!(kb = %kb_name, model = %m.name, dim = m.dim, "kb opened"),
        None => tracing::info!(
            kb = %kb_name,
            "kb opened: no embedding model configured (semantic/hybrid disabled)"
        ),
    }

    // SQ4 — optional cross-encoder reranker. Opt-in per kb; spawns a
    // `kb-embedder --reranker` subprocess (niced like the embedder) so the
    // daemon links no ONNX. The model load is slow, so the spawn+handshake
    // runs in spawn_blocking. Non-fatal: a load failure (download error /
    // missing binary) logs and leaves the reranker disabled, so search
    // keeps working.
    let reranker: Option<Arc<Mutex<kb_core::embed_ipc::RerankerClient>>> = if let Some(rname) =
        kb_section.reranker_model.as_deref()
    {
        let cache_dir = models_cache_dir(&paths.cache);
        let nice = indexer_section.resolved_indexer_nice();
        let rname_owned = rname.to_string();
        let kb_for_log = kb_name.clone();
        match tokio::task::spawn_blocking(move || {
            kb_core::embed_ipc::RerankerClient::spawn_ipc(&rname_owned, cache_dir, nice)
        })
        .await
        {
            Ok(Ok(r)) => {
                tracing::info!(kb = %kb_for_log, reranker = %rname, "kb opened: reranker loaded");
                Some(Arc::new(Mutex::new(r)))
            }
            Ok(Err(e)) => {
                tracing::warn!(kb = %kb_for_log, reranker = %rname, error = %e,
                        "reranker failed to load; search continues without reranking");
                None
            }
            Err(e) => {
                tracing::warn!(kb = %kb_for_log, error = %e,
                        "reranker load task panicked; search continues without reranking");
                None
            }
        }
    } else {
        None
    };

    // G7 — per-kb back-pressured ingest channel. Every producer (watcher,
    // reconciler, reindex route) pushes `WatchWork` through the `ingest` sink;
    // the indexer drains `ingest_rx`. The indexer reads ONLY this channel
    // (never the shared bus), so unrelated bus traffic can't make it lag, and a
    // bulk burst back-pressures the producer instead of dropping. The sink also
    // mirrors each event to the bus as a `watch.*` frame for observability
    // (TUI heatmap, SPA event log).
    let (ingest_tx, ingest_rx) =
        tokio::sync::mpsc::channel(kb_core::indexer::INGEST_QUEUE_CAPACITY);
    // X2 — the kb's shared ingest gate: load the durable sqlite truth
    // (excluded_files + sources.paused) into the runtime snapshot every
    // enforcement seam reads. Both loads are best-effort-with-warning: an
    // unreadable table degrades to "nothing excluded / unpaused" (the
    // pre-X2 behaviour) rather than failing bring-up.
    let gate = kb_core::exclusions::IngestGate::default();
    gate.set_skip_patterns(kb_section.skip_patterns.clone());
    match storage.list_exclusions().await {
        Ok(rows) => {
            if !rows.is_empty() {
                tracing::info!(kb = %kb_name, excluded = rows.len(), "loaded per-file exclusions");
            }
            gate.set_excluded(rows.into_iter().map(|r| r.path));
        }
        Err(e) => {
            tracing::warn!(kb = %kb_name, error = %e, "list_exclusions failed; exclusion gate starts empty");
        }
    }
    match storage.list_sources().await {
        Ok(rows) => {
            let paused = rows
                .iter()
                .any(|s| s.raw_slug == source_slug.as_str() && s.paused);
            if paused {
                tracing::info!(kb = %kb_name, "source is paused; ingest gated until resume (D6)");
            }
            gate.set_paused(paused);
        }
        Err(e) => {
            tracing::warn!(kb = %kb_name, error = %e, "list_sources failed; paused gate starts open");
        }
    }
    // X1 — install the resolved extension map on the sink so every producer
    // that holds it (watcher initial-walk + live gates, reconciler walk +
    // delete pass, reindex route) shares one ingest gate. X2 — same for the
    // exclusion/paused gate (cloning the sink shares the SAME gate; the
    // pause/resume route + exclusion ops flip it live via `ctx.ingest.gate()`).
    let ingest = kb_core::indexer::IngestSink::new(ingest_tx, bus.clone(), kb_name.clone())
        .with_extensions(ext_map.clone())
        .with_gate(gate.clone())
        // FUINDEX — the reconciler's recent-file window + re-check delay
        // scale with the configured watcher debounce.
        .with_debounce(Duration::from_millis(
            indexer_section.resolved_debounce_ms(),
        ))
        .with_delete_hold(paths.kb_deletes_held_file(kb_name));

    // v0.6 R1 — per-kb run + query history rings. One background task
    // subscribes to the firehose and routes the three relevant event
    // kinds (`index.start`, `index.complete`, `query`) into the rings.
    // The task dies naturally when the bus is dropped on daemon shutdown.
    // Subscribed before the indexer starts: a small corpus is indexed within
    // milliseconds, and its first runs would be missing from the list.
    let runs = Arc::new(kb_core::history::RunsRing::default());
    let queries = Arc::new(kb_core::history::QueriesRing::default());
    let runs_for_task = runs.clone();
    let queries_for_task = queries.clone();
    let kb_for_history = kb_name.clone();
    let mut history_rx = bus.subscribe();
    let mut hist_shutdown = shutdown_rx.clone();
    tasks.push(tokio::spawn(async move {
        loop {
            tokio::select! {
                // CE — also exit on shutdown (not only on bus-close, which
                // can't fire while other tasks still hold bus senders).
                _ = hist_shutdown.wait_for(|&d| d) => break,
                r = history_rx.recv() => match r {
                    Ok(env) => {
                        // v0.7.1 H5 — the bus is daemon-wide now, so filter
                        // to this kb's events before feeding its rings
                        // (mirrors the indexer's own kb filter).
                        if env.payload["kb"].as_str() != Some(kb_for_history.as_str()) {
                            continue;
                        }
                        kb_core::history::apply_envelope(&runs_for_task, &queries_for_task, &env);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }));

    let kb_for_indexer = kb_name.clone();
    let slug_for_indexer = source_slug.clone();
    let storage_for_indexer = storage.clone();
    let bus_for_indexer = bus.clone();
    let quarantine_dir = paths.quarantine_kb_dir(kb_name);
    let embedder_for_indexer = embedder.clone();
    // SQ5 — whether the indexer also produces passage chunks for this kb.
    let chunked_for_indexer = kb_section.chunked_embeddings;
    let pipeline_for_indexer = pipeline.clone();
    // X1 — the same resolved map the sink carries; the indexer uses it at the
    // parse-dispatch seam (Html vs Markdown).
    let ext_map_for_indexer = ext_map.clone();
    // X2 — the same shared gate the sink carries; the indexer consults it per
    // item at the top of `prepare_doc`.
    let gate_for_indexer = gate.clone();
    // FU1 — same shared DedupCache the routes rekey on relocate.
    let dedup_for_indexer = dedup.clone();
    // v0.3 G2 — review dir feeds the indexer's anchor-stale check.
    // Always provided in the daemon path; tests typically pass None.
    let review_dir_for_indexer = Some(paths.kb_review_dir(kb_name));
    let review_lock_for_indexer = review_lock;
    let artifact_host_suffix_for_indexer = config.server.artifact_host_suffix.clone();
    // Resolved here for the periodic reconcile-loop setup below (`Copy`, so the
    // `async move` capture leaves the value usable there). PF-I1 —
    // `resolved_reconcile_secs_for` layers `kb_section.reconcile_secs`
    // between the `KB_RECONCILE_SECS` env escape hatch (still trumps
    // everything) and the daemon-wide `[indexer] reconcile_secs`. The
    // periodic auto-compact ticker below (`compact_check_interval_secs`) is
    // ALSO spawned per kb inside this same function call, so it inherits
    // this per-kb value for free — no separate resolution needed there.
    let reconcile_secs = indexer_section.resolved_reconcile_secs_for(kb_section);
    let mut idx_shutdown = shutdown_rx.clone();
    tasks.push(tokio::spawn(async move {
        // CE — race the indexer against shutdown so a reload drops the future
        // (releasing its bus/storage/embedder clones + the ingest receiver)
        // rather than leaking the task + its kb-embedder subprocess. The
        // indexer does fire-and-forget writes through the storage actor, so
        // dropping it mid-flight is cancel-safe (a dropped oneshot just skips
        // the ack).
        tokio::select! {
            _ = kb_core::indexer::run_with_ingest(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_dir,
                ingest_rx,
                embedder_for_indexer,
                review_dir_for_indexer,
                Some(review_lock_for_indexer),
                artifact_host_suffix_for_indexer,
                versions_mode,
                pipeline_for_indexer,
                chunked_for_indexer,
                ext_map_for_indexer,
                gate_for_indexer,
                dedup_for_indexer,
            ) => {}
            _ = idx_shutdown.wait_for(|&d| d) => {}
        }
    }));

    // Watcher (drop = stop). Hold it inside the KbContext.
    // v0.7.x — debounce window respects `[indexer] debounce_ms` in
    // kb.toml + the `KB_DEBOUNCE_MS` env override (env wins). Pre-v0.7.x
    // the doc claimed env-overrideable but the code hardcoded the
    // default; this resolves that drift.
    let debounce_ms = indexer_section.resolved_debounce_ms();
    tracing::info!(
        kb = %kb_name,
        debounce_ms,
        "starting watcher",
    );
    // SC1 — seed the initial walk with the stored (path → mtime) snapshot
    // (the reconcile pass's G5 projection, fetched ONCE here) so a restart
    // over an already-indexed corpus walks stat-only and emits ~nothing,
    // instead of one create per file — each of which cost a read+hash and,
    // pre-SC1, an unconditional full-table-scan `touch_mtime` UPDATE
    // commit (the restart-with-backlog storm). Best-effort: on error the
    // walk falls back to full emission and the indexer's pre-gate dedups.
    let walk_known_mtimes: std::collections::HashMap<std::path::PathBuf, i64> =
        match storage.list_reconcile_rows().await {
            Ok(rows) => rows
                .into_iter()
                .filter_map(|(_id, path, mtime)| mtime.map(|m| (std::path::PathBuf::from(path), m)))
                .collect(),
            Err(e) => {
                tracing::warn!(
                    kb = %kb_name, error = %e,
                    "initial-walk mtime seed unavailable; walking the full corpus",
                );
                Default::default()
            }
        };
    let watcher = Watcher::start(
        WatcherConfig::new(kb_name.clone(), vec![source_path.clone()])
            .with_debounce(Duration::from_millis(debounce_ms))
            .with_skip_patterns(kb_section.skip_patterns.clone())
            .with_watch_mode(indexer_section.resolved_watch_mode())
            .with_poll_interval(Duration::from_millis(
                indexer_section.resolved_poll_interval_ms(),
            ))
            .with_known_mtimes(walk_known_mtimes),
        ingest.clone(),
    )?;

    // v0.7.x — periodic reconciliation pass. The notify-backed watcher
    // is fast in the common case but has known gaps: inotify queue
    // overflow on large bursts, NFS/FUSE mounts that don't deliver
    // events, the small race between the watcher's initial walk and its
    // arm-debouncer step, and dropped broadcast lag. The reconciler
    // walks the source folder on a fixed interval and emits
    // `watch.modify` envelopes for every `*.html`/`*.htm`; the
    // indexer's content-hash dedup gate makes byte-identical files
    // cheap, so the pass is near-free when nothing changed and acts as
    // a safety net for any class of missed event. Setting
    // `[indexer] reconcile_secs = 0` (or `KB_RECONCILE_SECS=0`, or —
    // PF-I1 — this kb's own `[kb.<name>] reconcile_secs = 0`)
    // disables. The first tick is a stable per-kb offset inside the
    // interval (never zero). `now + interval` for every corpus
    // phase-locks a multi-kb host so every reconcile wakes together.
    // The period stays `interval`.
    // (`reconcile_secs` was resolved above, before the indexer spawn.)
    // R1 — shared snapshot of the last completed reconcile pass. Lives
    // on the KbContext so /api/stats can read it; written by the
    // reconcile loop below on every tick and by a reindex. Wrapped in
    // a sync `Mutex` (not async) because writers and readers both hold
    // it for microseconds at most.
    let last_reconcile: Arc<std::sync::Mutex<Option<kb_core::indexer::ReconcileSummary>>> =
        Arc::new(std::sync::Mutex::new(None));
    if reconcile_secs > 0 {
        let bus_for_reconcile = bus.clone();
        let ingest_for_reconcile = ingest.clone();
        let kb_for_reconcile = kb_name.clone();
        let path_for_reconcile = source_path.clone();
        let storage_for_reconcile = storage.clone();
        let skips_for_reconcile = kb_section.skip_patterns.clone();
        let last_reconcile_for_task = last_reconcile.clone();
        let mut rec_shutdown = shutdown_rx.clone();
        let interval = Duration::from_secs(reconcile_secs);
        let first_delay = reconcile_first_delay(kb_name.as_str(), interval);
        let first_delay_ms = first_delay.as_millis() as u64;
        let rec_handle = tokio::spawn(async move {
            let mut ticker =
                tokio::time::interval_at(tokio::time::Instant::now() + first_delay, interval);
            // Skip ticks we couldn't run on time (e.g. an oversized
            // walk overran the interval) — we just want "walk again
            // soon", not a queued backlog.
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                // CE — exit on shutdown; this interval loop otherwise never
                // ends and would leak (doubling reconcile passes) on reload.
                tokio::select! {
                    _ = rec_shutdown.wait_for(|&d| d) => break,
                    _ = ticker.tick() => {}
                }
                let summary = kb_core::indexer::reconcile(
                    ingest_for_reconcile.clone(),
                    storage_for_reconcile.clone(),
                    path_for_reconcile.clone(),
                    skips_for_reconcile.clone(),
                )
                .await;
                tracing::info!(
                    kb = %kb_for_reconcile,
                    files = summary.files_walked,
                    deletes = summary.deletes_emitted,
                    elapsed_ms = summary.duration_ms,
                    "reconciliation pass complete",
                );
                // R1 — stash for /api/stats.
                record_reconcile(
                    &kb_for_reconcile,
                    &path_for_reconcile,
                    &last_reconcile_for_task,
                    summary,
                );
                // W1+: emit an SSE event so observability isn't
                // tracing-only. SPA / TUI subscribers can show
                // reconcile activity in the same activity log as the
                // live watcher events. Deep-review cross-cutting note.
                bus_for_reconcile.emit(
                    "reconcile.complete",
                    serde_json::json!({
                        "kb": kb_for_reconcile.as_str(),
                        "files": summary.files_walked,
                        "deletes": summary.deletes_emitted,
                        "duration_ms": summary.duration_ms,
                    }),
                );
                if summary.duration_ms > interval.as_millis() as u64 {
                    tracing::warn!(
                        kb = %kb_for_reconcile,
                        elapsed_ms = summary.duration_ms,
                        interval_ms = interval.as_millis() as u64,
                        "reconciliation pass slower than interval; consider raising reconcile_secs",
                    );
                }
            }
        });
        tasks.push(rec_handle);
        tracing::info!(
            kb = %kb_name,
            reconcile_secs,
            first_delay_ms,
            "reconciliation pass scheduled",
        );
    } else {
        tracing::info!(
            kb = %kb_name,
            "reconciliation pass disabled (reconcile_secs=0)",
        );
    }

    // SC1 (scale-lab flag a) — periodic auto-compact on its OWN ticker,
    // decoupled from the reconcile loop it used to ride as a tail call.
    // That coupling failed both ways: `reconcile_secs = 0` silently
    // disabled periodic compaction entirely, and during a bulk drain the
    // reconcile pass blocks on the full ingest channel for the whole
    // backlog (its emissions back-pressure), so the compact could never
    // run in exactly the fragment-heavy window it exists for (measured:
    // zero compaction passes across a 20k drain, 625+ fragments at
    // completion). The check itself is cheap manifest reads; the optimize
    // only runs when `wants_compaction` trips, and `compact_off_loop`
    // parks concurrent lance mutations, so firing mid-drain is safe and
    // keeps merge_insert costs from creeping with fragment count.
    //
    // This ticker is spawned once PER KB (this whole function runs once per
    // `[kb.*]` entry), so it's already per-kb in shape; PF-I1 makes it
    // follow the per-kb `reconcile_secs` too, for free, since it derives
    // from the SAME local `reconcile_secs` that PF-I1 resolved above via
    // `resolved_reconcile_secs_for` (no separate resolution call needed
    // here — `compact_check_interval_secs` itself stays a pure fn of
    // whatever interval it's handed).
    {
        let compact_secs = compact_check_interval_secs(reconcile_secs);
        let storage_for_compact = storage.clone();
        let bus_for_compact = bus.clone();
        let kb_for_compact = kb_name.clone();
        let mut cmp_shutdown = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            let interval = std::time::Duration::from_secs(compact_secs);
            let mut ticker =
                tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut futile = None;
            loop {
                tokio::select! {
                    _ = cmp_shutdown.wait_for(|&d| d) => break,
                    _ = ticker.tick() => {}
                }
                maybe_compact_kb(
                    kb_for_compact.as_str(),
                    &storage_for_compact,
                    &bus_for_compact,
                    true,
                    &mut futile,
                )
                .await;
            }
        }));
    }

    // v0.3 G3 — pre-compile any outbound scrubbing rules from kb.toml
    // so the artifact serve handler doesn't pay the regex compile cost
    // per-request. Invalid patterns warn + are dropped (see OutboundCache::from_section).
    let outbound = kb_section
        .outbound
        .as_ref()
        .and_then(crate::state::OutboundCache::from_section);

    // v0.5 P2 — resolve [kb.foo.atlas] overrides at boot. `None` k
    // = √n default; layout = Umap unless explicitly "pca".
    let atlas = crate::state::AtlasOverrides::from_section(kb_section.atlas.as_ref());

    // L4 — one-shot backfill seeder. For every memory artifact in
    // this memory-scoped kb that has no V0011 `memory_links_seeded`
    // row yet, write the `*` global sentinel + mark seeded. Keeps
    // back-compat: pre-V0010 memories stay "visible everywhere",
    // matching today's "all memory corpora recall everywhere"
    // mental model. Idempotent — re-running over a fully-seeded kb
    // is a no-op aside from one `list_docs` scan.
    if kb_section.memory_scope.is_some() {
        if let Err(e) = backfill_memory_links_seed(kb_name, &storage).await {
            tracing::warn!(
                kb = %kb_name,
                error = %e,
                "memory link backfill failed; pre-V0010 memories may not be globally visible",
            );
        }
    }

    let ctx = KbContext {
        kb_name: kb_name.clone(),
        source_path,
        source_slug,
        storage,
        bus,
        ingest,
        _watcher: Arc::new(watcher),
        embedder,
        vectors_current: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        reranker,
        chunked: kb_section.chunked_embeddings,
        graph_boost: kb_section.graph_boost,
        typo_tolerance: kb_section.search.typo_tolerance,
        outbound,
        atlas,
        resurface: kb_core::resurface::ResurfaceWeights::from_section(
            kb_section.resurface.as_ref(),
        ),
        runs,
        queries,
        skip_patterns: kb_section.skip_patterns.clone(),
        last_reconcile,
        reconcile_secs,
        memory_scope: kb_section.memory_scope.clone(),
        kind: config.corpus_kind(kb_name.as_str()),
        default_search_category: kb_section.default_search_category.clone(),
        // CT-F5 — an absent `[kb.*.slo]` resolves to the all-`None`
        // default, which still yields a full report (measured, unjudged).
        slo_targets: kb_section.slo.unwrap_or_default().targets(),
        slo_recall_window_days: kb_section.slo.unwrap_or_default().recall_window_days(),
        code_url: kb_section.code_url.clone(),
        code_repos: kb_section.code_repos.clone(),
        project_slugs: kb_section.project_slugs.clone(),
        memory_decay_policy: kb_section.decay_policy.as_deref().and_then(|s| {
            let parsed = kb_core::memory::DecayPolicy::parse(s);
            if parsed.is_none() {
                tracing::warn!(
                    kb = %kb_name,
                    value = s,
                    "ignoring unknown [kb.*] decay_policy; expected strict|balanced|loose"
                );
            }
            parsed
        }),
        git_root,
        git_binding,
        versions_mode,
        reading_progress: kb_section.reading_progress_enabled(),
        gallery_cache: Arc::new(std::sync::Mutex::new(None)),
        links_cache: Arc::new(std::sync::Mutex::new(None)),
        edges_cache: Arc::new(std::sync::Mutex::new(None)),
        facets_cache: Arc::new(std::sync::Mutex::new(None)),
        atlas_points_cache: Arc::new(std::sync::Mutex::new(None)),
        atlas_recompute: Arc::new(std::sync::Mutex::new(None)),
        // SC5 — same resolved map already installed on `ingest` +
        // `ext_map_for_indexer` above; last use, so moved (not cloned).
        ext_map,
        // FU1 — shared with indexer task (clone already moved into spawn).
        dedup,
    };
    let (behind, docs) = ctx.vectors_behind().await;
    if behind > 0 {
        tracing::warn!(
            kb = %kb_name,
            behind,
            docs,
            "documents still have vectors of another model; `kb reindex --kb {kb_name}` makes \
             them again. While there are many, this corpus is searched by words"
        );
    }
    Ok((ctx, tasks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_warns_about_a_desk_corpus_that_outsiders_read() {
        let log_of = |corpora: &str| {
            let cfg = KbConfig::from_toml_str(&format!(
                "[server.capture]\ndesk_kb = \"notes\"\n[kb.alpha]\npath = \"/tmp/a\"\n\
                 [kb.notes]\npath = \"/tmp/n\"\n[guest]\nenabled = true\n\
                 hostname = \"guest.example.com\"\ncorpora = {corpora}\n"
            ))
            .unwrap();
            let file = tempfile::NamedTempFile::new().unwrap();
            let sub = tracing_subscriber::fmt()
                .with_ansi(false)
                .with_writer(std::sync::Arc::new(file.reopen().unwrap()))
                .finish();
            let _all = crate::test_log::ask_every_subscriber();
            tracing::subscriber::with_default(sub, || warn_desk_corpus(&cfg));
            std::fs::read_to_string(file.path()).unwrap()
        };
        let log = log_of("[\"notes\"]");
        assert!(log.contains("WARN") && log.contains("desk_kb"), "{log}");
        assert!(log.contains("guest link"), "{log}");
        assert_eq!(log_of("[\"alpha\"]"), "");
    }

    /// Both listeners go through `nodelay`: an accepted connection sends at once.
    #[tokio::test]
    async fn accepted_connections_have_nodelay_set() {
        let mut listener = nodelay(TcpListener::bind("127.0.0.1:0").await.unwrap());
        let addr = axum::serve::Listener::local_addr(&listener).unwrap();
        let (client, (accepted, _)) = tokio::join!(
            TcpStream::connect(addr),
            axum::serve::Listener::accept(&mut listener),
        );
        client.unwrap();
        assert!(accepted.nodelay().unwrap());
    }

    /// kb-sibling/1 — the per-kb boot guard, as this daemon experiences it.
    /// `bring_up_kb` opens every kb's `index.db` through
    /// `StorageActor::spawn` → `kb_core::storage::sqlite::Db::open`, which
    /// refuses a volume a NEWER binary already forward-migrated; the error
    /// propagates all the way out of `serve_with_paths`, so the daemon does
    /// not come up at all. The too-new history row is FABRICATED (real
    /// migrations are immutable) at `schema_epoch() + 1000`.
    // invariant:2 kb-sibling/1 schema-epoch boot refuse
    #[test]
    fn per_kb_index_db_refuses_to_open_when_the_volume_epoch_is_ahead() {
        use kb_core::storage::sqlite::{schema_epoch, Db};

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.db");
        let ahead = schema_epoch() + 1_000;
        Db::open(&path).expect("first open migrates normally");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute(
                "INSERT INTO refinery_schema_history (version, name, applied_on, checksum) \
                 VALUES (?1, 'from_a_newer_binary', '', '0')",
                [ahead],
            )
            .unwrap();
        }

        let msg = match Db::open(&path) {
            Ok(_) => panic!("a forward-migrated volume must refuse to open"),
            Err(e) => e.to_string(),
        };
        assert!(msg.contains("refusing to boot"), "{msg}");
        assert!(msg.contains(&format!("V{ahead}")), "{msg}");
        assert!(msg.contains(&format!("V{}", schema_epoch())), "{msg}");
        assert!(msg.contains("index.db"), "{msg}");
    }

    /// The passing case: a volume at the SAME epoch as this binary opens
    /// normally (the steady-state boot every daemon start performs).
    #[test]
    fn per_kb_index_db_opens_when_the_volume_epoch_equals_the_binary_epoch() {
        use kb_core::storage::sqlite::{schema_epoch, Db};

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.db");
        Db::open(&path).unwrap();
        let conn = rusqlite::Connection::open(&path).unwrap();
        let on_disk: u32 = conn
            .query_row(
                "SELECT MAX(version) FROM refinery_schema_history",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(on_disk, schema_epoch());
        drop(conn);
        Db::open(&path).expect("re-opening at an equal epoch must boot");
    }

    /// A freshly compacted dataset (few fragments, few versions) must NOT
    /// compact in either mode. `(rows=5000, fragments=33)` is the pin: excess
    /// over `ceil(5000/2048)` is 30, under the slack, so the periodic path
    /// does not fire.
    #[test]
    fn wants_compaction_healthy_is_false() {
        assert!(!wants_compaction(91, 1, 5, false));
        assert!(!wants_compaction(91, 1, 5, true));
        assert!(!wants_compaction(5_000, 33, 5, true));
        assert!(!wants_compaction(5_000, 33, 5, false));
    }

    /// SC1 — the periodic auto-compact ticker is decoupled from the
    /// reconcile loop: `reconcile_secs = 0` no longer disables it (it
    /// falls back to the default cadence), and a configured reconcile
    /// interval keeps the pre-SC1 rhythm.
    #[test]
    fn compact_check_interval_decouples_from_disabled_reconcile() {
        assert_eq!(compact_check_interval_secs(0), COMPACT_CHECK_SECS_DEFAULT);
        assert_eq!(compact_check_interval_secs(60), 60);
        assert_eq!(compact_check_interval_secs(3600), 3600);
    }

    /// perf-05 — first reconcile ticks are a stable per-kb offset inside
    /// the interval, not one shared `now + interval` deadline.
    #[test]
    fn reconcile_first_delay_spreads_corpora_inside_the_interval() {
        let interval = Duration::from_secs(600);
        let names = ["platform", "memory", "sessions", "docs", "kb"];
        let delays: Vec<Duration> = names
            .iter()
            .map(|n| reconcile_first_delay(n, interval))
            .collect();
        assert!(
            delays.iter().all(|d| !d.is_zero() && *d <= interval),
            "every first delay must sit in (0, interval]: {delays:?}"
        );
        assert!(
            delays.iter().any(|d| *d != delays[0]),
            "distinct corpora must not all share the first deadline: {delays:?}"
        );
        for n in names {
            assert_eq!(
                reconcile_first_delay(n, interval),
                reconcile_first_delay(n, interval),
                "offset for {n} must be stable"
            );
        }
        // Sub-2 ms intervals cannot be split at millisecond granularity.
        assert_eq!(
            reconcile_first_delay("platform", Duration::from_millis(1)),
            Duration::from_millis(1)
        );
    }

    /// A 90s pass is not repeated within 15 minutes (`10 × 90s`). No prior
    /// duration still runs. A zero duration does not lock the corpus out.
    #[test]
    fn compact_backoff_skips_within_10x_last_duration() {
        let ninety = Duration::from_secs(90);
        let fifteen_min = Duration::from_secs(15 * 60);
        assert!(
            compact_backoff_skip(Some(ninety), Duration::from_secs(15 * 60 - 1)),
            "a 90s pass must not repeat inside ~15 minutes"
        );
        assert!(
            !compact_backoff_skip(Some(ninety), fifteen_min),
            "the window is strict < 10×, so the boundary may run"
        );
        assert!(!compact_backoff_skip(None, Duration::ZERO));
        assert!(
            !compact_backoff_skip(None, fifteen_min),
            "a corpus that has never compacted must still compact"
        );
        assert!(
            !compact_backoff_skip(Some(Duration::ZERO), Duration::from_secs(3600)),
            "a 0 duration must not lock the corpus out"
        );
        assert!(compact_backoff_skip(
            Some(Duration::from_secs(1)),
            Duration::from_secs(9)
        ));
        assert!(!compact_backoff_skip(
            Some(Duration::from_secs(1)),
            Duration::from_secs(10)
        ));
    }

    /// A pass that merged nothing holds the next one until the count moves by
    /// a whole slack or the hour is over; ordinary single writes do not.
    #[test]
    fn futile_backoff_holds_until_the_count_moves_or_an_hour_passes() {
        let last = FutilePass {
            ended: std::time::Instant::now(),
            fragments: 200,
        };
        let tick = Duration::from_secs(60);
        assert!(futile_backoff_skip(&last, 200, tick));
        assert!(futile_backoff_skip(&last, 231, tick));
        assert!(futile_backoff_skip(&last, 169, tick));
        assert!(!futile_backoff_skip(&last, 232, tick));
        assert!(!futile_backoff_skip(&last, 168, tick));
        assert!(futile_backoff_skip(
            &last,
            200,
            COMPACT_FUTILE_RETRY - Duration::from_secs(1)
        ));
        assert!(!futile_backoff_skip(&last, 200, COMPACT_FUTILE_RETRY));
    }

    /// Futile is "no net reduction": a one-for-one rewrite counts as futile.
    #[test]
    fn a_pass_is_futile_unless_it_lowers_the_fragment_count() {
        let out = |removed, added| kb_core::storage::lance::CompactStats {
            fragments_removed: removed,
            fragments_added: added,
            ..Default::default()
        };
        for (removed, added) in [(0, 0), (1, 1)] {
            let pass = futile_pass(200, &out(removed, added)).expect("futile");
            assert_eq!(pass.fragments, 200);
        }
        assert!(futile_pass(200, &out(3, 2)).is_none());
    }

    /// The ticker's own path: a fragmented dataset is left alone while the
    /// last pass is on record as futile at this count, compacted once the
    /// count has moved, and a pass that merged clears the record.
    #[tokio::test]
    async fn maybe_compact_honours_and_clears_the_futile_record() {
        use kb_core::storage::{schema::Doc, StorageActor};
        let tmp = tempfile::tempdir().unwrap();
        let storage =
            StorageActor::spawn(tmp.path().join("lance"), tmp.path().join("index.db"), None)
                .await
                .unwrap();
        for i in 0..COMPACT_EXCESS_FRAGMENTS + 2 {
            let mut doc = Doc::placeholder(format!("d{i}"), format!("/tmp/d{i}.html"));
            doc.body = format!("body {i}");
            storage.upsert_doc(doc).await.unwrap();
        }
        let stats = storage.dataset_stats().await.unwrap();
        assert!(
            wants_compaction(stats.rows, stats.fragments, stats.versions, true),
            "{stats:?}"
        );
        let bus = kb_core::events::EventBus::default();
        let mut rx = bus.subscribe();
        let record = |fragments| {
            Some(FutilePass {
                ended: std::time::Instant::now(),
                fragments,
            })
        };

        let mut futile = record(stats.fragments);
        maybe_compact_kb("t", &storage, &bus, true, &mut futile).await;
        assert!(rx.try_recv().is_err(), "a futile pass was repeated");
        assert!(futile.is_some());

        let mut futile = record(stats.fragments + COMPACT_EXCESS_FRAGMENTS);
        maybe_compact_kb("t", &storage, &bus, true, &mut futile).await;
        assert_eq!(rx.try_recv().unwrap().type_, "maintenance.compact.started");
        assert_eq!(rx.try_recv().unwrap().type_, "maintenance.compact.done");
        assert!(futile.is_none(), "a pass that merged keeps no record");
        assert!(storage.dataset_stats().await.unwrap().fragments < stats.fragments);
    }

    /// The line that sets the record: a real pass that merges nothing leaves
    /// one. The startup version cap starts it, on a dataset that a pass has
    /// just compacted.
    #[tokio::test]
    async fn a_pass_that_merges_nothing_leaves_a_futile_record() {
        use kb_core::storage::{schema::Doc, StorageActor};
        let tmp = tempfile::tempdir().unwrap();
        let storage =
            StorageActor::spawn(tmp.path().join("lance"), tmp.path().join("index.db"), None)
                .await
                .unwrap();
        for i in 0..=COMPACT_MAX_VERSIONS {
            let mut doc = Doc::placeholder("d", "/tmp/d.html");
            doc.body = format!("body {i}");
            storage.upsert_doc(doc).await.unwrap();
        }
        storage.compact_all().await.unwrap();
        while storage
            .last_compact()
            .is_some_and(|l| compact_backoff_skip(Some(l.duration), l.ended.elapsed()))
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let bus = kb_core::events::EventBus::default();
        let mut futile = None;
        maybe_compact_kb("t", &storage, &bus, false, &mut futile).await;
        assert!(
            futile.is_some(),
            "a pass that merged nothing left no record"
        );
    }

    /// Excess over `ceil(rows / target)` fires in both modes. lancedb's
    /// `small_fragments` is not the signal. `(rows=5000, fragments=200)`
    /// is the pin for the periodic path.
    #[test]
    fn wants_compaction_excess_fragments_fires_both_modes() {
        assert!(wants_compaction(5_000, 200, 5, true));
        assert!(wants_compaction(5_000, 200, 5, false));
        // 91 rows expects 1 fragment. 32 total is excess 31 — one under.
        assert!(!wants_compaction(91, COMPACT_EXCESS_FRAGMENTS, 5, true));
        assert!(wants_compaction(91, COMPACT_EXCESS_FRAGMENTS + 1, 5, true));
        assert!(wants_compaction(91, COMPACT_EXCESS_FRAGMENTS + 1, 5, false));
    }

    /// The version cap fires at STARTUP (old versions are prunable on a
    /// fresh boot) but is deliberately IGNORED in the periodic path —
    /// recent versions can't be pruned inside the retention window, so
    /// honouring it there compacts every tick forever.
    #[test]
    fn wants_compaction_version_cap_is_startup_only() {
        assert!(wants_compaction(91, 1, COMPACT_MAX_VERSIONS + 100, false));
        assert!(!wants_compaction(91, 1, COMPACT_MAX_VERSIONS + 100, true));
    }

    /// The fragments-per-row ratio is also startup-only. It only matters
    /// when absolute excess is still under the bar (a tiny corpus).
    /// `rows == 0` guards both terms.
    #[test]
    fn wants_compaction_ratio_is_startup_only_and_guards_empty() {
        // 3 rows, 27 fragments → 9 per row > 8, excess = 26 < 32.
        let shredded = 3 * (COMPACT_FRAGMENTS_PER_ROW + 1);
        assert!(wants_compaction(3, shredded, 5, false));
        assert!(!wants_compaction(3, shredded, 5, true));
        assert!(!wants_compaction(0, 1000, 5, false));
        assert!(!wants_compaction(0, 0, 0, true));
    }

    /// Kbs on one model share one embedder, a kb without a model has none, and
    /// making them starts nothing.
    #[test]
    fn one_embedder_for_each_model() {
        let tmp = tempfile::tempdir().unwrap();
        let mut config = KbConfig::from_toml_str(
            r#"
            [defaults]
            embedding_model = "bge-large-en-v1.5"
            [kb.a]
            path = "/a"
            [kb.b]
            path = "/b"
            [kb.c]
            path = "/c"
            embedding_model = "bge-small-en-v1.5"
            "#,
        )
        .unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "default");
        let embedders = make_embedders(&config, &paths).unwrap();
        let mut models: Vec<_> = embedders.keys().copied().collect();
        models.sort_unstable();
        assert_eq!(models, ["bge-large-en-v1.5", "bge-small-en-v1.5"]);

        config.defaults.embedding_model = None;
        config.defaults.disable_embedder_fallback = true;
        let embedders = make_embedders(&config, &paths).unwrap();
        assert_eq!(embedders.keys().collect::<Vec<_>>(), [&"bge-small-en-v1.5"]);
    }

    /// The model most kbs use is loaded first; a kb without a name of its own
    /// counts for the default one.
    #[test]
    fn the_model_most_kbs_use_comes_first() {
        let mut text = String::from(
            "[defaults]\nembedding_model = \"bge-small-en-v1.5\"\n[kb.a]\npath = \"/a\"\n",
        );
        for (kb, model) in [
            ("b", "bge-m3"),
            ("c", "bge-m3"),
            ("d", "bge-large-en-v1.5"),
            ("e", "bge-m3"),
            ("f", "bge-small-en-v1.5"),
        ] {
            text += &format!("[kb.{kb}]\npath = \"/{kb}\"\nembedding_model = \"{model}\"\n");
        }
        let config = KbConfig::from_toml_str(&text).unwrap();
        assert_eq!(
            models_by_use(&config),
            ["bge-m3", "bge-small-en-v1.5", "bge-large-en-v1.5"]
        );
        assert!(memory_models(&config).is_empty());
    }

    /// The first load ends only after the second one has begun.
    #[tokio::test]
    async fn a_model_that_hangs_does_not_keep_the_next_one_waiting() {
        let (free, hangs) = std::sync::mpsc::channel::<()>();
        let (ran, mut order) = tokio::sync::mpsc::unbounded_channel();
        let first = ran.clone();
        let loads: Vec<Box<dyn FnOnce() + Send>> = vec![
            Box::new(move || {
                let _ = hangs.recv();
                first.send("first").unwrap();
            }),
            Box::new(move || {
                ran.send("second").unwrap();
                drop(free);
            }),
        ];
        let all = async {
            in_turn(loads, Duration::from_millis(50)).await;
            [order.recv().await, order.recv().await]
        };
        let order = tokio::time::timeout(Duration::from_secs(30), all).await;
        assert_eq!(order.unwrap(), [Some("second"), Some("first")]);
    }

    /// An indexer that holds the embedder batch after batch sees the load in
    /// the lane of the searches. Nothing is started: the stop comes first.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn a_load_goes_before_the_batches_of_an_indexer() {
        let model = "bge-large-en-v1.5";
        let config = KbConfig::from_toml_str(&format!(
            "[kb.a]\npath = \"/a\"\nembedding_model = \"{model}\"\n"
        ))
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let embedders = make_embedders(&config, &KbPaths::rooted_at(tmp.path(), "t")).unwrap();
        let cache = Arc::new(crate::embed_cache::QueryEmbedCache::new(4));
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let waiting = |some: bool| async move {
            for _ in 0..3000 {
                if (kb_core::embed::pending_query_count(model) > 0) == some {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the load is waiting: not {some}");
        };
        let task = {
            let _indexer = embedders[model].lock().unwrap();
            let task = start_embedders(&config, &embedders, &cache, stopped);
            waiting(true).await;
            assert!(cache.is_starting(model));
            stop.send(true).unwrap();
            task
        };
        task.await.unwrap();
        waiting(false).await;
        assert_eq!(embedders[model].lock().unwrap().respawn_count(), 0);
    }

    /// A wedged drain (server future that never completes, like an SSE
    /// connection that ignored the close) must not block exit past the
    /// grace period once shutdown fires.
    #[tokio::test]
    async fn drain_deadline_forces_exit_when_server_hangs() {
        let (tx, rx) = tokio::sync::watch::channel(false);
        let never = std::future::pending::<Result<()>>();
        let grace = Duration::from_millis(80);
        let task = tokio::spawn(run_with_drain_deadline(never, rx, grace));

        // Before the signal, the deadline clock hasn't started — the helper
        // stays pending even past what would be the grace window.
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(
            !task.is_finished(),
            "must keep serving until shutdown fires"
        );

        tx.send(true).unwrap();
        // Now the grace clock runs; the helper resolves shortly after.
        let res = tokio::time::timeout(Duration::from_secs(2), task).await;
        assert!(res.is_ok(), "must force-exit within the grace window");
        assert!(
            res.unwrap().expect("join").is_ok(),
            "deadline path returns Ok"
        );
    }

    /// When the server future completes on its own (drain finished), the
    /// helper returns the server's result rather than waiting out the grace.
    /// The 60s grace would dominate if the deadline arm were taken — the
    /// test passing instantly proves the server arm wins.
    #[tokio::test]
    async fn drain_deadline_returns_server_result_when_it_completes() {
        // Already shutting down, but the server drains immediately.
        let (_tx, rx) = tokio::sync::watch::channel(true);
        let server = async { Ok::<(), anyhow::Error>(()) };
        let res = run_with_drain_deadline(server, rx, Duration::from_secs(60)).await;
        assert!(res.is_ok(), "server result is propagated");
    }

    /// A server error is propagated, not swallowed by the deadline arm.
    #[tokio::test]
    async fn drain_deadline_propagates_server_error() {
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let server = async { Err::<(), anyhow::Error>(anyhow::anyhow!("bind failed")) };
        let res = run_with_drain_deadline(server, rx, Duration::from_secs(60)).await;
        assert!(res.is_err(), "server error surfaces");
    }

    // ---- X1 — event→webhook bridge ----

    /// No config / empty url / empty types → no task spawned. An
    /// unconfigured daemon must not start a webhook subscriber.
    #[test]
    fn webhook_bridge_disabled_when_unconfigured() {
        let bus = Arc::new(EventBus::default());
        let (_tx, rx) = tokio::sync::watch::channel(false);
        assert!(spawn_webhook_bridge(bus.clone(), rx.clone(), None).is_none());
        assert!(spawn_webhook_bridge(
            bus.clone(),
            rx.clone(),
            Some(kb_core::config::WebhooksSection {
                url: "  ".into(),
                types: vec!["artifact.indexed".into()],
                timeout_ms: None,
                allow_private: false,
            })
        )
        .is_none());
        assert!(spawn_webhook_bridge(
            bus.clone(),
            rx.clone(),
            Some(kb_core::config::WebhooksSection {
                url: "http://127.0.0.1:1/hook".into(),
                types: vec![],
                timeout_ms: None,
                allow_private: false,
            })
        )
        .is_none());
        // SSRF default: private targets refuse at spawn (no task).
        assert!(spawn_webhook_bridge(
            bus,
            rx,
            Some(kb_core::config::WebhooksSection {
                url: "http://169.254.169.254/latest/meta-data/".into(),
                types: vec!["artifact.indexed".into()],
                timeout_ms: None,
                allow_private: false,
            })
        )
        .is_none());
    }

    // ---- R3 — opt-in retention prune ----

    /// The spawn decision: an unset `[retention]` yields no windows (→ no
    /// task); a set window resolves to seconds. Mirrors the "no idle task
    /// when the feature is off" invariant without building a daemon.
    #[test]
    fn retention_windows_off_when_unset_on_when_set() {
        use kb_core::config::RetentionSection;
        const DAY: i64 = 86_400;

        let off = RetentionSection::default();
        assert!(
            retention_windows(&off).is_none(),
            "no window set → no prune task"
        );

        let history_only = RetentionSection {
            history_days: Some(30),
            reading_sections_days: None,
        };
        assert_eq!(
            retention_windows(&history_only),
            Some((Some(30 * DAY), None)),
            "a history window arms the task"
        );

        let both = RetentionSection {
            history_days: Some(30),
            reading_sections_days: Some(7),
        };
        assert_eq!(
            retention_windows(&both),
            Some((Some(30 * DAY), Some(7 * DAY)))
        );
    }

    /// End-to-end: the bridge POSTs only envelopes whose `type` is in the
    /// allowlist, and the task joins when the shutdown watch flips.
    #[tokio::test]
    async fn webhook_bridge_forwards_only_selected_types_and_joins_on_shutdown() {
        use axum::{routing::post, Json, Router};

        // A tiny sink server that records the `type` of each event it gets.
        let received = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = received.clone();
        let app = Router::new().route(
            "/hook",
            post(move |body: Json<serde_json::Value>| {
                let sink = sink.clone();
                async move {
                    if let Some(t) = body.0.get("type").and_then(|v| v.as_str()) {
                        sink.lock().unwrap().push(t.to_string());
                    }
                    axum::http::StatusCode::OK
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let bus = Arc::new(EventBus::default());
        let (sd_tx, sd_rx) = tokio::sync::watch::channel(false);
        let handle = spawn_webhook_bridge(
            bus.clone(),
            sd_rx,
            Some(kb_core::config::WebhooksSection {
                url: format!("http://{addr}/hook"),
                types: vec![
                    "artifact.indexed".into(),
                    "comment.added".into(),
                    "session.state".into(),
                ],
                timeout_ms: Some(2000),
                allow_private: false,
            }),
        )
        .expect("bridge spawns when configured");

        // What a restarted daemon hears again is no news to a webhook.
        bus.emit(
            "session.state",
            serde_json::json!({"session_id": "s", "blocked": true, "resent": true}),
        );

        bus.emit(
            "artifact.indexed",
            serde_json::json!({"kb": "canon", "id": "a"}),
        );
        bus.emit("query", serde_json::json!({"kb": "canon"})); // not in allowlist
        bus.emit(
            "comment.added",
            serde_json::json!({"kb": "canon", "cid": "c1"}),
        );

        // Poll until both selected events land (or time out).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            if received.lock().unwrap().len() >= 2 || tokio::time::Instant::now() > deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let mut got = received.lock().unwrap().clone();
        got.sort();
        assert_eq!(
            got,
            vec!["artifact.indexed".to_string(), "comment.added".to_string()],
            "only allowlisted event types are forwarded (query dropped)"
        );

        // Shutdown flips → the task must observe the watch and return.
        sd_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("bridge task joins promptly on shutdown")
            .expect("task did not panic");

        server.abort();
    }

    // ---- CE4 — serve_loop decision helpers ----
    // (The full restart + rollback integration test lives in CE5, where
    // PUT /api/config provides the in-process restart trigger.)

    #[test]
    fn configs_equal_detects_changes() {
        let a = KbConfig::default();
        let mut b = KbConfig::default();
        assert!(configs_equal(&a, &b), "identical defaults compare equal");
        b.server.addr = "0.0.0.0:9999".into();
        assert!(!configs_equal(&a, &b), "an addr change is detected");
    }

    #[test]
    fn load_config_for_serve_defaults_on_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let c = load_config_for_serve(&tmp.path().join("nope.toml"));
        assert!(c.config.kb.is_empty());
        assert_eq!(
            c.config.server.addr, "127.0.0.1:4000",
            "falls back to defaults"
        );
        assert!(c.file.is_none());
    }

    #[test]
    fn load_config_for_serve_reads_existing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kb.toml");
        std::fs::write(&path, "[server]\naddr = \"127.0.0.1:4321\"\n").unwrap();
        assert_eq!(
            load_config_for_serve(&path).config.server.addr,
            "127.0.0.1:4321"
        );
    }

    #[test]
    fn a_rollback_puts_the_previous_file_back() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kb.toml");
        let good_text = "# mine\n[server]\naddr = \"127.0.0.1:4321\"\n";
        std::fs::write(&path, good_text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let good = LoadedConfig::read(&path).unwrap();

        std::fs::write(&path, "[server]\naddr = \"127.0.0.1:4322\"\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let rejected = LoadedConfig::read(&path).unwrap();

        restore_config_file(&path, &rejected, &good);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), good_text);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read_dir(tmp.path()).unwrap().count(),
            1,
            "no staging file left behind"
        );

        // Someone edited the file after the rejected save: keep their edit.
        std::fs::write(&path, "# by hand\n").unwrap();
        restore_config_file(&path, &rejected, &good);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# by hand\n");

        // There was no file before the save: there is none after either.
        let absent = LoadedConfig {
            config: KbConfig::default(),
            file: None,
        };
        let rejected = LoadedConfig::read(&path).unwrap();
        restore_config_file(&path, &rejected, &absent);
        assert!(!path.exists());
    }

    fn backup_section(hours: Option<u64>) -> kb_core::config::BackupSection {
        kb_core::config::BackupSection {
            schedule_hours: hours,
            ..Default::default()
        }
    }

    #[test]
    fn backup_schedule_period_unset_spawns_nothing() {
        assert!(
            backup_schedule_period(&backup_section(None)).is_none(),
            "absent schedule_hours must not arm a task"
        );
        assert!(
            backup_schedule_period(&backup_section(Some(0))).is_none(),
            "0 is unset, not a period"
        );
        assert_eq!(
            backup_schedule_period(&backup_section(Some(24))),
            Some(Duration::from_secs(24 * 3_600))
        );
    }

    #[tokio::test]
    async fn backup_schedule_joins_on_shutdown_and_unset_spawns_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(KbPaths::rooted_at(tmp.path(), "sched"));
        let handles = Arc::new(KbHandles::new("sched".into(), paths, chrono::Utc::now()));
        assert!(spawn_backup_schedule(handles.clone(), &backup_section(None)).is_none());
        assert!(spawn_backup_schedule(handles.clone(), &backup_section(Some(0))).is_none());

        // Keep a receiver alive so `send` succeeds even if the task has not
        // subscribed yet. The watch value is what the task observes.
        let _rx = handles.shutdown.subscribe();
        let task = spawn_backup_schedule(handles.clone(), &backup_section(Some(24)))
            .expect("a positive schedule_hours spawns");
        handles.shutdown.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("shutdown must stop the backup schedule task")
            .expect("task did not panic");
    }

    /// A restart runs the backup only when one is owed; otherwise the first
    /// run waits until a tarball is a period old.
    #[test]
    fn the_first_scheduled_backup_waits_until_one_is_owed() {
        use std::time::SystemTime;
        const HOUR: Duration = Duration::from_secs(3_600);
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "sched");
        paths.ensure_dirs().unwrap();
        let kbs = [quiet_kb(&paths, "docs"), quiet_kb(&paths, "notes")];
        // Later than any directory this test creates.
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(2_100_000_000);
        let period = 24 * HOUR;
        let tarball = |kb: &str, written: SystemTime| {
            let path = paths.exports.join(format!("{kb}-20260101-000000.tar.gz"));
            std::fs::write(&path, b"x").unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(written).unwrap();
            path
        };
        let delay = |remote: bool| first_backup_delay(&paths, &kbs, period, remote, now);

        assert_eq!(delay(false), Duration::ZERO, "no kb has a tarball");
        let docs = tarball("docs", now - 5 * HOUR);
        assert_eq!(delay(false), Duration::ZERO, "notes has no tarball");
        let notes = tarball("notes", now - 20 * HOUR);
        assert_eq!(delay(false), 4 * HOUR, "the oldest one decides");

        assert_eq!(delay(true), Duration::ZERO, "neither copy left the host");
        kb_core::storage::backup::mark_uploaded(&docs).unwrap();
        assert_eq!(delay(true), Duration::ZERO, "one copy is still missing");
        kb_core::storage::backup::mark_uploaded(&notes).unwrap();
        assert_eq!(delay(true), 4 * HOUR);

        tarball("notes", now - 30 * HOUR);
        assert_eq!(delay(false), 19 * HOUR, "notes is unchanged: docs decides");
        let index = std::fs::File::options()
            .write(true)
            .open(paths.kb_sqlite(&kbs[1]))
            .unwrap();
        index.set_modified(now - HOUR).unwrap();
        assert_eq!(delay(false), Duration::ZERO, "changed and a period old");
        tarball("notes", now + HOUR);
        assert_eq!(delay(false), 19 * HOUR, "a future date counts as new");
    }

    /// A task that ignores the shutdown signal is aborted after the deadline,
    /// so nothing it holds outlives the restart. One that ends in time is
    /// waited for.
    #[tokio::test(start_paused = true)]
    async fn teardown_aborts_a_task_that_outlasts_the_deadline() {
        let held = Arc::new(());
        let (stuck, orderly) = (held.clone(), held.clone());
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = finished.clone();
        let tasks = vec![
            tokio::spawn(async move {
                let _held = stuck;
                std::future::pending::<()>().await;
            }),
            tokio::spawn(async move {
                let _held = orderly;
                tokio::time::sleep(Duration::from_secs(1)).await;
                done.store(true, std::sync::atomic::Ordering::SeqCst);
            }),
        ];
        teardown_tasks(tasks, Vec::new()).await;
        assert!(finished.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(Arc::strong_count(&held), 1, "the stuck task let go");
    }

    /// A3-13 — the scheduler's stat-walk skip probe runs on the blocking
    /// pool, not on a runtime worker. Deterministic: the runtime's ONLY
    /// blocking thread is held by the test, so a probe that really goes
    /// through `spawn_blocking` cannot finish until the thread is released,
    /// while one running inline on the worker would finish at once.
    #[test]
    fn backup_skip_probe_runs_on_the_blocking_pool() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let tmp = tempfile::tempdir().unwrap();
            let paths = KbPaths::rooted_at(tmp.path(), "sched");
            paths.ensure_dirs().unwrap();
            let kb = KbName::new("notes").unwrap();
            let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
            let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
            let hold = tokio::task::spawn_blocking(move || {
                let _ = started_tx.send(());
                let _ = release_rx.recv();
            });
            started_rx.await.unwrap();
            let cfg = backup_section(Some(24));
            let fut = backup_one_kb(&paths, &kb, &cfg, true);
            tokio::pin!(fut);
            assert!(
                tokio::time::timeout(Duration::from_millis(300), &mut fut)
                    .await
                    .is_err(),
                "the stat walk finished while the blocking pool was saturated: it ran on the async worker"
            );
            release_tx.send(()).unwrap();
            let out = tokio::time::timeout(Duration::from_secs(10), &mut fut)
                .await
                .expect("completes once the blocking thread is free")
                .unwrap();
            assert!(matches!(out, ScheduledBackup::Skipped), "{out:?}");
            hold.await.unwrap();
        });
    }

    #[tokio::test]
    async fn backup_one_kb_skips_unchanged_index_and_writes_after_a_write() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "sched");
        paths.ensure_dirs().unwrap();
        let kb = KbName::new("notes").unwrap();
        std::fs::create_dir_all(paths.kb_state(&kb)).unwrap();
        {
            let mut db = kb_core::storage::sqlite::Db::open(&paths.kb_sqlite(&kb)).unwrap();
            db.history_record_search("hello", 1_700_000_000, "operator")
                .unwrap();
        }
        let ancient = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let recent = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_003_600);
        std::fs::File::options()
            .write(true)
            .open(paths.kb_sqlite(&kb))
            .unwrap()
            .set_modified(ancient)
            .unwrap();
        // WAL commits do not bump index.db. A sidecar left at "now" by
        // Db::open would look like a write newer than the tarball.
        let wal = {
            let mut os = paths.kb_sqlite(&kb).into_os_string();
            os.push("-wal");
            std::path::PathBuf::from(os)
        };
        if wal.is_file() {
            std::fs::File::options()
                .write(true)
                .open(&wal)
                .unwrap()
                .set_modified(ancient)
                .unwrap();
        }
        let prior = paths.exports.join("notes-20260101-000000.tar.gz");
        std::fs::write(&prior, b"already exported").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&prior)
            .unwrap()
            .set_modified(recent)
            .unwrap();

        match backup_one_kb(&paths, &kb, &backup_section(Some(24)), true)
            .await
            .unwrap()
        {
            ScheduledBackup::Skipped => {}
            other => panic!("unchanged index must be skipped, got {other:?}"),
        }
        let stamped = std::fs::read_dir(&paths.exports)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name().to_str().is_some_and(|n| {
                    n.starts_with("notes-")
                        && n.ends_with(".tar.gz")
                        && n != "notes-20260101-000000.tar.gz"
                })
            })
            .count();
        assert_eq!(stamped, 0, "a skip must not write another tarball");

        std::fs::File::options()
            .write(true)
            .open(paths.kb_sqlite(&kb))
            .unwrap()
            .set_modified(recent + Duration::from_secs(60))
            .unwrap();
        match backup_one_kb(&paths, &kb, &backup_section(Some(24)), true)
            .await
            .unwrap()
        {
            ScheduledBackup::Written { path, remote } => {
                assert!(path.is_file(), "written path missing: {}", path.display());
                assert!(
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("notes-") && n.ends_with(".tar.gz")),
                    "export must land in the scheduled name, got {}",
                    path.display()
                );
                assert_eq!(
                    remote, None,
                    "an unconfigured [backup] attempts no off-host copy"
                );
            }
            other => panic!("an index write since the tarball must export, got {other:?}"),
        }
    }

    /// O2 — the scheduler runs the GC-B4 off-host copy the `kb backup` CLI
    /// verb has always run. Before this, `[backup] schedule_hours` +
    /// `remote_cmd` + `remote_dest` produced a clean `kb config validate`,
    /// a `backup-age: PASS` doctor line, and a daily tarball that never
    /// left the host — the exact SPOF docs/self-host.md:667 forbids.
    #[tokio::test]
    async fn scheduled_backup_copies_off_host_and_surfaces_a_failed_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "sched");
        paths.ensure_dirs().unwrap();
        let kb = KbName::new("notes").unwrap();
        std::fs::create_dir_all(paths.kb_state(&kb)).unwrap();
        {
            let mut db = kb_core::storage::sqlite::Db::open(&paths.kb_sqlite(&kb)).unwrap();
            db.history_record_search("hello", 1_700_000_000, "operator")
                .unwrap();
        }

        let off_host = tmp.path().join("off-host");
        std::fs::create_dir(&off_host).unwrap();
        let ok_cfg = kb_core::config::BackupSection {
            remote_cmd: Some(vec!["cp".into(), "{src}".into(), "{dest}".into()]),
            remote_dest: Some(off_host.to_string_lossy().into_owned()),
            schedule_hours: Some(24),
            ..Default::default()
        };
        let ScheduledBackup::Written { path, remote } =
            backup_one_kb(&paths, &kb, &ok_cfg, true).await.unwrap()
        else {
            panic!("no tarball was packed")
        };
        assert_eq!(
            remote,
            Some(kb_core::storage::backup::RemoteCopyOutcome::Ok),
            "a configured [backup] must actually copy off-host"
        );
        assert!(path.is_file(), "the local tarball must survive the copy");
        assert!(
            off_host.join(path.file_name().unwrap()).is_file(),
            "the remote target never received the tarball"
        );

        // A fresh write, or the tick would skip on the tarball just made.
        std::fs::File::options()
            .write(true)
            .open(paths.kb_sqlite(&kb))
            .unwrap()
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(60))
            .unwrap();

        // A uploader that cannot run must be reported as a failure of the
        // COPY, not swallowed into a "backup written" success — and must
        // not turn the completed local tarball into an Err.
        let broken = kb_core::config::BackupSection {
            remote_cmd: Some(vec!["/no/such/uploader-binary-xyz".into(), "{src}".into()]),
            remote_dest: Some("remote:bucket/path".into()),
            schedule_hours: Some(24),
            ..Default::default()
        };
        let ScheduledBackup::Written { path, remote } =
            backup_one_kb(&paths, &kb, &broken, true).await.unwrap()
        else {
            panic!("no tarball was packed")
        };
        assert!(path.is_file(), "a failed copy must not delete the tarball");
        assert!(
            matches!(
                &remote,
                Some(kb_core::storage::backup::RemoteCopyOutcome::Failed { .. })
            ),
            "a failed off-host copy must not be reported as success, got {remote:?}"
        );
        assert_eq!(
            remote_status(remote.as_ref()),
            "failed",
            "the bus payload token must not read as a success"
        );
    }

    /// A kb whose index and sidecars are all older than any tarball the
    /// next export will carry, so a second tick skips.
    fn quiet_kb(paths: &KbPaths, name: &str) -> KbName {
        let kb = KbName::new(name).unwrap();
        std::fs::create_dir_all(paths.kb_state(&kb)).unwrap();
        {
            let mut db = kb_core::storage::sqlite::Db::open(&paths.kb_sqlite(&kb)).unwrap();
            db.history_record_search(name, 1_700_000_000, "operator")
                .unwrap();
        }
        let ancient = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        for f in [paths.kb_sqlite(&kb), {
            let mut os = paths.kb_sqlite(&kb).into_os_string();
            os.push("-wal");
            std::path::PathBuf::from(os)
        }] {
            if f.is_file() {
                std::fs::File::options()
                    .write(true)
                    .open(&f)
                    .unwrap()
                    .set_modified(ancient)
                    .unwrap();
            }
        }
        kb
    }

    /// v0.44 B1 / A3-1 — with the documented `copyto {src} {dest}` shape
    /// and ONE `remote_dest`, every kb used to overwrite the same object
    /// and every copy still reported ok. Two kbs must land as two objects.
    #[tokio::test]
    async fn scheduled_copy_gives_every_kb_its_own_remote_object() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "sched");
        paths.ensure_dirs().unwrap();
        let docs = quiet_kb(&paths, "docs");
        let memory = quiet_kb(&paths, "memory");
        let off_host = tmp.path().join("off-host");
        std::fs::create_dir(&off_host).unwrap();
        // The uploader RECORDS the {dest} argument it was handed ($0), so a
        // scheduler that passes the bare `remote_dest` to every kb (the old
        // behaviour) yields two identical lines and fails the assertions.
        let log = tmp.path().join("dest.log");
        let cfg = kb_core::config::BackupSection {
            remote_cmd: Some(vec![
                "sh".into(),
                "-c".into(),
                format!("echo \"$0\" >> '{}'", log.display()),
                "{dest}".into(),
            ]),
            remote_dest: Some(format!("{}/bucket", off_host.display())),
            schedule_hours: Some(24),
            ..Default::default()
        };
        let mut local = Vec::new();
        for (i, kb) in [&docs, &memory].into_iter().enumerate() {
            let ScheduledBackup::Written { path, remote } =
                backup_one_kb(&paths, kb, &cfg, i == 0).await.unwrap()
            else {
                panic!("{kb} was not exported")
            };
            assert_eq!(
                remote,
                Some(kb_core::storage::backup::RemoteCopyOutcome::Ok)
            );
            local.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
        let dests: Vec<String> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        assert_eq!(dests.len(), 2, "one upload per kb, got {dests:?}");
        assert_ne!(dests[0], dests[1], "two kbs shared one remote object");
        for name in &local {
            assert!(
                dests.contains(&format!("{}/bucket/{name}", off_host.display())),
                "no upload targeted {name}; dests = {dests:?}"
            );
        }
    }

    /// v0.44 B1 / A3-4 — a failed upload of a QUIET kb is retried from the
    /// existing tarball instead of being skipped forever, and a recorded
    /// success stops the retries.
    #[tokio::test]
    async fn a_failed_upload_is_retried_while_the_kb_is_quiet() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "sched");
        paths.ensure_dirs().unwrap();
        let kb = quiet_kb(&paths, "notes");
        let off_host = tmp.path().join("off-host");
        std::fs::create_dir(&off_host).unwrap();
        let broken = kb_core::config::BackupSection {
            remote_cmd: Some(vec!["/no/such/uploader-binary-xyz".into(), "{src}".into()]),
            remote_dest: Some("remote:bucket".into()),
            schedule_hours: Some(24),
            ..Default::default()
        };
        let ScheduledBackup::Written { path, remote } =
            backup_one_kb(&paths, &kb, &broken, true).await.unwrap()
        else {
            panic!("first tick must export")
        };
        assert!(matches!(
            remote,
            Some(kb_core::storage::backup::RemoteCopyOutcome::Failed { .. })
        ));
        assert!(!kb_core::storage::backup::is_uploaded(&path));

        let working = kb_core::config::BackupSection {
            remote_cmd: Some(vec!["cp".into(), "{src}".into(), "{dest}".into()]),
            remote_dest: Some(off_host.to_string_lossy().into_owned()),
            schedule_hours: Some(24),
            ..Default::default()
        };
        match backup_one_kb(&paths, &kb, &working, true).await.unwrap() {
            ScheduledBackup::Retried {
                path: again,
                remote,
            } => {
                assert_eq!(
                    again, path,
                    "the EXISTING tarball is retried, not re-packed"
                );
                assert_eq!(
                    remote,
                    Some(kb_core::storage::backup::RemoteCopyOutcome::Ok)
                );
            }
            other => panic!("a quiet kb with an un-uploaded tarball must retry, got {other:?}"),
        }
        assert!(off_host.join(path.file_name().unwrap()).is_file());
        assert!(kb_core::storage::backup::is_uploaded(&path));
        assert!(matches!(
            backup_one_kb(&paths, &kb, &working, true).await.unwrap(),
            ScheduledBackup::Skipped
        ));
    }

    /// v0.44 B1 / A3-3 — the schedule prunes to `keep_exports` per kb.
    #[tokio::test]
    async fn the_schedule_prunes_old_exports_after_a_write() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "sched");
        paths.ensure_dirs().unwrap();
        let kb = quiet_kb(&paths, "notes");
        for day in ["01", "02", "03"] {
            let f = paths
                .exports
                .join(format!("notes-202601{day}-000000.tar.gz"));
            std::fs::write(&f, b"old").unwrap();
            std::fs::File::options()
                .write(true)
                .open(&f)
                .unwrap()
                .set_modified(
                    std::time::SystemTime::UNIX_EPOCH
                        + Duration::from_secs(1_600_000_000 + day.parse::<u64>().unwrap()),
                )
                .unwrap();
        }
        let cfg = kb_core::config::BackupSection {
            schedule_hours: Some(24),
            keep_exports: Some(2),
            ..Default::default()
        };
        // The old tarballs predate the index, so this tick exports.
        let ScheduledBackup::Written { path, .. } =
            backup_one_kb(&paths, &kb, &cfg, true).await.unwrap()
        else {
            panic!("expected an export")
        };
        let left: Vec<String> = std::fs::read_dir(&paths.exports)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("notes-") && n.ends_with(".tar.gz"))
            .collect();
        assert_eq!(left.len(), 2, "keep_exports = 2, found {left:?}");
        assert!(left.contains(&path.file_name().unwrap().to_str().unwrap().to_string()));
    }
}
