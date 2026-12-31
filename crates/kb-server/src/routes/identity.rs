//! `GET /api/identity` — daemon self-description (topic 11 §B.1).
//!
//! v0.34 Y1 — also carries the resolved per-request user + identity source.
//!
//! kb-sibling/1 — also the daemon's version HELLO
//! (`sibling_protocol`/`sibling_major`/`schema_epoch` beside the existing
//! `build_sha`): the endpoint a sibling daemon handshakes against before
//! its first real call. Every field here is ADDITIVE; `/healthz` stays pure
//! liveness and learns nothing about schema or protocol.

use crate::middleware::{Identity, IdentitySource};
use crate::state::KbHandles;
use axum::{
    extract::{ConnectInfo, Extension, State},
    http::header,
    response::IntoResponse,
    Json,
};
use serde::Serialize;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct IdentityResponse {
    pub name: String,
    /// Tag-derived `git describe` stamp (e.g. `0.13-42-g9fd65fd`), NOT
    /// the Cargo version — the workspace pins that at 0.0.0 forever and
    /// versions via tags. Injected by the launching bin via
    /// `kb_server::set_build_stamp` (probe: `kb-buildstamp`'s build.rs);
    /// `0.0.0-dev` when unset or absent git.
    pub version: &'static str,
    pub host: String,
    pub kbs: Vec<String>,
    pub started_at: String,
    /// v0.6 — artifact-subdomain suffix the daemon dispatches on
    /// (e.g. `.artifacts.localhost` for dev, `.artifacts.example.com`
    /// for production). The SPA uses this to build iframe `src` URLs.
    pub artifact_host_suffix: String,
    /// v0.6 — parent SPA origin (scheme + host[+port]) the daemon
    /// considers authoritative. The SPA can cross-check against
    /// `window.location.origin` to detect a mis-wired proxy.
    pub parent_origin: String,
    /// Git commit this binary was built from (injected via
    /// `kb_server::set_build_stamp`, e.g. `39d1ca6` or `39d1ca6-dirty`;
    /// `unknown` when unset or absent git — the SPA no-ops on it). The SPA
    /// compares it against its own bundle stamp and warns on drift — a
    /// stale daemon serving a fresh bundle is the white-screen footgun.
    pub build_sha: &'static str,
    /// v0.34 Y1 — resolved attribution username for this request.
    pub user: String,
    /// v0.34 Y1 — how identity was resolved: `"header"` | `"token"` |
    /// `"legacy"` | `"loopback"` | `"unauthenticated"` (no credential and not
    /// loopback; only `KB_ALLOW_NO_AUTH=1` admits it).
    pub identity_source: &'static str,
    /// v0.34 W1 — the CONFIGURED `[identity].operator` name. Legacy rows
    /// (no `user` attribution) belong to this identity; the SPA edit
    /// gate needs it to mirror the server's `forbid_if_not_owner` rule
    /// without hardcoding the default.
    pub operator: String,
    /// kb-sibling/1 Hello — the contract name a sibling daemon handshakes
    /// on before its first real call (`kb_core::sibling::SIBLING_PROTOCOL`).
    /// A different string is a DIFFERENT contract, not a newer one.
    pub sibling_protocol: &'static str,
    /// kb-sibling/1 Hello — the contract's major version. A sibling that
    /// speaks a different major fails CLOSED rather than guessing.
    pub sibling_major: u32,
    /// kb-sibling/1 Hello — this binary's schema epoch (highest EMBEDDED
    /// migration version; one binary, one epoch). The same number
    /// `Db::open`'s boot guard compares each per-kb volume against, so an
    /// operator can read "which binary is this" off the wire without
    /// shelling into the container.
    pub schema_epoch: u32,
    /// T13 — whether THIS request's caller may use the terminal surface at all: `[terminal] enabled`
    /// AND the caller class T11's gate admits. Computed per request, never cached, so the SPA can
    /// hide/disable-with-caption BEFORE a refused attach (same pattern as kb-code's
    /// `review_mutations_admitted`). NOT a grant: Origin + intent header + ticket still apply.
    pub terminal_admitted: bool,
    /// Random per-state-dir instance marker (32 lowercase hex, no paths,
    /// non-secret): the same value the daemon wrote to `<state>/state-instance`
    /// at boot. A CLI compares it with the marker in the state dir IT can read
    /// to learn whether it is looking at the daemon's own state
    /// (`kb doctor --hooks`, `backup-age`). `null` when the daemon could not
    /// persist one (unwritable state dir): "not verified", never a mismatch.
    /// A daemon from before this field omits it entirely.
    pub state_instance: Option<String>,
    /// TERMDOC — what the daemon is configured to do on the terminal tier, names and flags
    /// only (no paths, `browse_roots`, counts or content). Computed per request. A daemon from
    /// before this field omits it entirely; `kb doctor --hooks` reads it instead of calling any
    /// terminal route.
    pub terminal: TerminalIdentity,
    /// Whether `[share]` publishing is configured and whether the daemon process
    /// holds a token for it: two booleans, never a token, a length or an env var
    /// name. Computed per request. A daemon from before this field omits it
    /// entirely; `kb daemon doctor` reads it to warn about a missing token.
    pub share: ShareIdentity,
    /// Whether the guest tier is on and whether THIS request's caller may use its operator
    /// routes. Flags only (no Host, no corpora, no counts). Computed per request, never cached,
    /// never omitted; independent of `[terminal]`. A daemon from before this field omits it
    /// entirely.
    pub guest: GuestIdentity,
    /// The corpus of the desk, for `kb desk` without `--kb` and for `kb doctor --hooks`.
    /// A daemon from before this field omits it entirely.
    pub desk: DeskIdentity,
}

/// `[server.capture] desk_kb` as `GET /api/identity` reports it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DeskIdentity {
    /// The configured name, else `null` (never omitted). It may name a corpus that `kbs`
    /// does not list: then the key is wrong.
    pub kb: Option<String>,
    /// The boundaries that may serve that corpus: `"reader"`, `"guest"`, or neither.
    pub served_by: Vec<&'static str>,
}

/// Build the identity `desk` block from the live config. Pure.
pub(crate) fn desk_identity(cfg: &kb_core::config::KbConfig) -> DeskIdentity {
    DeskIdentity {
        kb: cfg.desk_kb().map(str::to_string),
        served_by: cfg.desk_served_by(),
    }
}

/// `[guest]` as `GET /api/identity` reports it: two flags.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct GuestIdentity {
    /// `[guest] enabled`.
    pub enabled: bool,
    /// `[guest] enabled` AND the caller class the guest gate admits
    /// (`[guest] refuse_token_callers`), with a present peer. NOT a grant: Origin and the
    /// `X-Kb-Intent: guest` header still apply.
    pub admitted: bool,
}

/// `[share]` as `GET /api/identity` reports it: flags only.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ShareIdentity {
    /// At least one of `[share.cloudflare]` / `[share.github]` is configured.
    pub configured: bool,
    /// At least one configured host has a non-empty token in the daemon's
    /// environment. `false` whenever `configured` is `false`.
    pub token_present: bool,
}

/// Build the identity `share` block. `env` looks a variable up by name (the
/// process environment in production); a blank value counts as absent, the
/// same predicate `config::read_secret_env` applies (also mirrored by
/// `routes::config::env_presence`; keep the three in step). Pure given `env`.
pub(crate) fn share_identity(
    s: &kb_core::config::ShareSection,
    env: impl Fn(&str) -> Option<String>,
) -> ShareIdentity {
    let has = |name: &str| env(name).is_some_and(|v| !v.trim().is_empty());
    let cf = s.cloudflare.as_ref().map(|c| has(&c.api_token_env));
    let gh = s.github.as_ref().map(|g| has(&g.token_env));
    ShareIdentity {
        configured: cf.is_some() || gh.is_some(),
        token_present: cf == Some(true) || gh == Some(true),
    }
}

/// TERMDOC — `[terminal]` as `GET /api/identity` reports it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct TerminalIdentity {
    /// `[terminal] enabled`.
    pub enabled: bool,
    /// `[terminal.files]` when a corpus is configured, else `null` (never omitted).
    pub files: Option<TerminalFilesIdentity>,
    /// Whether the operator may run a command on the terminal's host
    /// (`POST /api/terms/{id}/exec`): `[terminal] enabled` AND `[terminal] exec`. `false`
    /// whenever the tier is off. A config flag, NOT a grant: the terminal gate still applies.
    /// A daemon from before this field omits it.
    pub exec: bool,
    /// Whether the browser of an agent may be watched and taken over:
    /// `[terminal] enabled` AND `[terminal] browser`. A config flag, NOT a grant. A daemon
    /// from before this field omits it.
    pub browser: bool,
}

/// TERMDOC — the configured files corpus: its name and the federation flag, nothing else.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct TerminalFilesIdentity {
    pub kb: String,
    pub federated: bool,
}

/// TERMDOC — build the identity `terminal` block from the live config. Pure.
pub(crate) fn terminal_identity(t: &kb_core::config::TerminalSection) -> TerminalIdentity {
    TerminalIdentity {
        enabled: t.enabled(),
        files: t.files_kb().map(|kb| TerminalFilesIdentity {
            kb: kb.to_string(),
            federated: t.files_kb_federated(),
        }),
        exec: t.enabled() && t.exec(),
        browser: t.enabled() && t.browser(),
    }
}

/// T13 — whether THIS request's caller may use the terminal surface at all.
///
/// Pure: `enabled` AND the gate's caller-class step ([`caller_class_admitted`]),
/// WITHOUT the Origin/intent parts. Computed per request, never cached. NOT a
/// grant: Origin + intent header + ticket still apply. `peer` itself decides
/// nothing beyond fail-closed when it is missing (invariant #3): a `Token`
/// caller on loopback is refused exactly as the gate refuses it, a
/// trusted-proxy `Header` caller is admitted exactly as the gate admits it, and
/// an `Unauthenticated` one is refused.
pub(crate) fn terminal_admitted_for(
    enabled: bool,
    peer: Option<IpAddr>,
    source: IdentitySource,
    refuse_token_callers: bool,
) -> bool {
    tier_admitted_for(enabled, peer, source, refuse_token_callers)
}

/// Whether THIS request's caller may use the guest tier's operator routes:
/// the same body as [`terminal_admitted_for`] (one shared private function),
/// fed from `[guest]` instead of `[terminal]`. The guest gate's own responses
/// belong to a later unit.
pub(crate) fn guest_admitted_for(
    enabled: bool,
    peer: Option<IpAddr>,
    source: IdentitySource,
    refuse_token_callers: bool,
) -> bool {
    tier_admitted_for(enabled, peer, source, refuse_token_callers)
}

fn tier_admitted_for(
    enabled: bool,
    peer: Option<IpAddr>,
    source: IdentitySource,
    refuse_token_callers: bool,
) -> bool {
    enabled
        && peer.is_some()
        && crate::terminal::gate::caller_class_admitted(source, refuse_token_callers)
}

pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> impl IntoResponse {
    let host = std::env::var("HOSTNAME").unwrap_or_else(|_| "localhost".to_string());
    let stamp = crate::build_stamp();
    // T13 — terminal admission, per request (invariant #3: read the peer
    // from the extension, fail closed when missing). The probe shares the
    // gate's caller-class step, so it equals what the gate would admit
    // (Origin/intent aside).
    let (enabled, refuse, terminal, share, guest_enabled, guest_refuse, desk) = {
        let cfg = state.config.read().await;
        (
            cfg.terminal.enabled(),
            cfg.terminal.refuse_token_callers(),
            terminal_identity(&cfg.terminal),
            share_identity(&cfg.share, |k| std::env::var(k).ok()),
            cfg.guest.enabled,
            cfg.guest.refuse_token_callers,
            desk_identity(&cfg),
        )
    };
    let peer_ip = peer.as_ref().map(|Extension(ConnectInfo(addr))| addr.ip());
    let terminal_admitted = terminal_admitted_for(enabled, peer_ip, identity.source, refuse);
    let guest = GuestIdentity {
        enabled: guest_enabled,
        admitted: guest_admitted_for(guest_enabled, peer_ip, identity.source, guest_refuse),
    };
    let body = Json(IdentityResponse {
        name: state.daemon_name.clone(),
        version: stamp.version,
        host,
        kbs: state.kbs.keys().map(|k| k.to_string()).collect(),
        started_at: state.started_at.to_rfc3339(),
        artifact_host_suffix: state.origin.artifact_host_suffix.clone(),
        parent_origin: state.origin.parent_origin.clone(),
        build_sha: stamp.build_sha,
        user: identity.user.clone(),
        identity_source: identity.source.as_str(),
        operator: state.operator_user().to_string(),
        sibling_protocol: kb_core::sibling::SIBLING_PROTOCOL,
        sibling_major: kb_core::sibling::SIBLING_MAJOR,
        schema_epoch: kb_core::storage::sqlite::schema_epoch(),
        terminal_admitted,
        state_instance: state.state_instance.clone(),
        terminal,
        share,
        guest,
        desk,
    });
    // `no-store`: the SPA cross-checks this against window.location to
    // detect a mis-wired proxy — a cached response from a different
    // origin would defeat the check.
    ([(header::CACHE_CONTROL, "no-store")], body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term_cfg(json: serde_json::Value) -> kb_core::config::TerminalSection {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn desk_identity_names_the_key_and_who_else_reads_it() {
        let of = |toml: &str| {
            let cfg = kb_core::config::KbConfig::from_toml_str(toml).unwrap();
            serde_json::to_value(desk_identity(&cfg)).unwrap()
        };
        assert_eq!(
            of("[kb.only]\npath = \"/srv/only\"\n"),
            serde_json::json!({"kb": null, "served_by": []}),
            "one corpus is not a choice"
        );
        assert_eq!(
            of(
                "[server.capture]\ndesk_kb = \"notes\"\n[kb.a]\npath = \"/srv/a\"\n\
                [kb.notes]\npath = \"/srv/notes\"\n\
                [guest]\nenabled = true\nhostname = \"guest.example.com\"\ncorpora = [\"notes\"]\n"
            ),
            serde_json::json!({"kb": "notes", "served_by": ["guest"]})
        );
    }

    #[test]
    fn terminal_identity_reports_names_and_flags_only() {
        let off =
            serde_json::to_value(terminal_identity(&term_cfg(serde_json::json!({})))).unwrap();
        assert_eq!(
            off,
            serde_json::json!({"enabled": false, "files": null, "exec": false, "browser": false})
        );

        let on = serde_json::to_value(terminal_identity(&term_cfg(serde_json::json!({
            "enabled": true,
            "files": {"kb": "files", "federated": true, "browse_roots": ["/canary-browse-root"]}
        }))))
        .unwrap();
        assert_eq!(
            on,
            serde_json::json!({
                "enabled": true,
                "files": {"kb": "files", "federated": true},
                "exec": false,
                "browser": false
            })
        );
        assert!(
            !on.to_string().contains("canary-browse-root"),
            "browse_roots must never ride the identity body"
        );

        let no_files = serde_json::to_value(terminal_identity(&term_cfg(
            serde_json::json!({"enabled": true}),
        )))
        .unwrap();
        assert_eq!(
            no_files,
            serde_json::json!({"enabled": true, "files": null, "exec": false, "browser": false})
        );
    }

    /// EXEC: `terminal.exec` is true only with the tier AND `[terminal] exec` on.
    #[test]
    fn terminal_identity_exec_needs_the_tier_and_the_key() {
        let exec_of = |json: serde_json::Value| terminal_identity(&term_cfg(json)).exec;
        assert!(!exec_of(serde_json::json!({})));
        assert!(!exec_of(serde_json::json!({"enabled": true})));
        assert!(!exec_of(
            serde_json::json!({"enabled": true, "exec": false})
        ));
        assert!(
            !exec_of(serde_json::json!({"exec": true})),
            "exec on with the tier off must report false"
        );
        assert!(!exec_of(
            serde_json::json!({"enabled": false, "exec": true})
        ));
        assert!(exec_of(serde_json::json!({"enabled": true, "exec": true})));
    }

    /// BROWSER: true only with the tier AND `[terminal] browser` on.
    #[test]
    fn terminal_identity_browser_needs_the_tier_and_the_key() {
        let of = |json: serde_json::Value| terminal_identity(&term_cfg(json)).browser;
        assert!(!of(serde_json::json!({"browser": true})));
        assert!(!of(serde_json::json!({"enabled": true})));
        assert!(of(serde_json::json!({"enabled": true, "browser": true})));
    }

    /// EXEC: the same cells through the handler, so the flag is on the wire
    /// under `terminal.exec` and is never omitted.
    #[tokio::test]
    async fn identity_reports_terminal_exec_per_config() {
        use axum::body::to_bytes;
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "t"));
        for (toml, want) in [
            ("", false),
            ("[terminal]\nenabled = true\n", false),
            ("[terminal]\nexec = true\n", false),
            ("[terminal]\nenabled = false\nexec = true\n", false),
            ("[terminal]\nenabled = true\nexec = true\n", true),
        ] {
            let cfg = kb_core::config::KbConfig::from_toml_str(toml).unwrap();
            let state = Arc::new(
                KbHandles::new("t".to_string(), paths.clone(), chrono::Utc::now())
                    .with_config(cfg, tmp.path().join("kb.toml")),
            );
            let resp = get(
                State(state),
                Extension(Identity {
                    user: "u".to_string(),
                    source: IdentitySource::Loopback,
                }),
                Some(Extension(ConnectInfo(SocketAddr::from((
                    [127, 0, 0, 1],
                    5,
                ))))),
            )
            .await
            .into_response();
            let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(v["terminal"]["exec"], want, "{toml:?}");
        }
    }

    fn share_cfg(cf: bool, gh: bool) -> kb_core::config::ShareSection {
        let mut v = serde_json::json!({});
        if cf {
            v["cloudflare"] = serde_json::json!({
                "account_id": "1234567890",
                "team_domain": "t.example.com",
                "api_token_env": "TEST_CF"
            });
        }
        if gh {
            v["github"] = serde_json::json!({"owner": "example", "token_env": "TEST_GH"});
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn share_identity_not_configured() {
        let env = |_: &str| Some("set".to_string());
        let got = share_identity(&share_cfg(false, false), env);
        assert_eq!(
            got,
            ShareIdentity {
                configured: false,
                token_present: false
            }
        );
    }

    #[test]
    fn share_identity_configured_with_token() {
        let env = |k: &str| (k == "TEST_CF").then(|| "secret-value".to_string());
        let got = share_identity(&share_cfg(true, false), env);
        assert_eq!(
            got,
            ShareIdentity {
                configured: true,
                token_present: true
            }
        );
        // Flags only: the value and the variable name never ride the body.
        let body = serde_json::to_string(&got).unwrap();
        assert!(
            !body.contains("secret") && !body.contains("TEST_CF"),
            "{body}"
        );
    }

    #[test]
    fn share_identity_configured_without_token() {
        let blank = |k: &str| (k == "TEST_CF").then(|| "  ".to_string());
        let got = share_identity(&share_cfg(true, true), blank);
        assert_eq!(
            got,
            ShareIdentity {
                configured: true,
                token_present: false
            }
        );
        let none = share_identity(&share_cfg(false, true), |_: &str| None);
        assert!(none.configured && !none.token_present);
    }

    #[test]
    fn share_identity_one_host_with_token_one_without_counts_as_present() {
        let env = |k: &str| (k == "TEST_GH").then(|| "secret-value".to_string());
        let got = share_identity(&share_cfg(true, true), env);
        assert!(got.configured && got.token_present);
    }

    #[test]
    fn terminal_admitted_is_false_when_disabled_even_on_loopback() {
        let peer = Some(IpAddr::from([127, 0, 0, 1]));
        assert!(!terminal_admitted_for(
            false,
            peer,
            IdentitySource::Loopback,
            true
        ));
    }

    #[test]
    fn terminal_admitted_is_true_for_an_admitted_caller_when_enabled() {
        let peer = Some(IpAddr::from([127, 0, 0, 1]));
        assert!(terminal_admitted_for(
            true,
            peer,
            IdentitySource::Loopback,
            true
        ));
    }

    #[test]
    fn terminal_admitted_fails_closed_without_connect_info() {
        assert!(!terminal_admitted_for(
            true,
            None,
            IdentitySource::Loopback,
            true
        ));
    }

    #[test]
    fn terminal_admitted_refuses_token_on_loopback() {
        // The gate refuses Token/Legacy callers ahead of the loopback
        // classification, so the probe must refuse them too even when
        // the peer is loopback.
        let peer = Some(IpAddr::from([127, 0, 0, 1]));
        assert!(!terminal_admitted_for(
            true,
            peer,
            IdentitySource::Token,
            true
        ));
        assert!(!terminal_admitted_for(
            true,
            peer,
            IdentitySource::Legacy,
            true
        ));
    }

    #[test]
    fn terminal_admitted_admits_header_via_proxy() {
        // The trusted-hop `Header` SPA arrives from a non-loopback peer
        // address, but the gate admits it by identity source — the probe
        // must admit it too.
        let peer = Some(IpAddr::from([10, 0, 0, 1]));
        assert!(terminal_admitted_for(
            true,
            peer,
            IdentitySource::Header,
            true
        ));
    }

    #[test]
    fn neither_probe_admits_an_unauthenticated_caller() {
        let peer = Some(IpAddr::from([203, 0, 113, 9]));
        for refuse in [true, false] {
            assert!(!terminal_admitted_for(
                true,
                peer,
                IdentitySource::Unauthenticated,
                refuse
            ));
            assert!(!guest_admitted_for(
                true,
                peer,
                IdentitySource::Unauthenticated,
                refuse
            ));
        }
    }

    /// GCONF - the named cells of the terminal's admission matrix, run for the
    /// guest probe. The cross cases (one tier on, the other off) go through
    /// the handler in `identity_reports_the_guest_flags_with_the_terminal_off`.
    #[test]
    fn guest_admitted_matrix_is_independent_of_the_terminal() {
        let lo = Some(IpAddr::from([127, 0, 0, 1]));
        let proxy = Some(IpAddr::from([10, 0, 0, 1]));
        // Named cells of the matrix (the terminal's tests, run for the guest).
        assert!(!guest_admitted_for(
            false,
            lo,
            IdentitySource::Loopback,
            true
        ));
        assert!(guest_admitted_for(true, lo, IdentitySource::Loopback, true));
        assert!(!guest_admitted_for(
            true,
            None,
            IdentitySource::Loopback,
            true
        ));
        assert!(!guest_admitted_for(true, lo, IdentitySource::Token, true));
        assert!(!guest_admitted_for(true, lo, IdentitySource::Legacy, true));
        assert!(guest_admitted_for(
            true,
            proxy,
            IdentitySource::Header,
            true
        ));
        assert!(guest_admitted_for(true, lo, IdentitySource::Token, false));
    }

    /// GCONF - end to end through the handler: `guest` is always present,
    /// reflects `[guest]` alone (with `[terminal]` off), and is per request.
    #[tokio::test]
    async fn identity_reports_the_guest_flags_with_the_terminal_off() {
        use axum::body::to_bytes;
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "t"));
        let get_for = |cfg: kb_core::config::KbConfig, source: IdentitySource| {
            let state = Arc::new(
                KbHandles::new("t".to_string(), paths.clone(), chrono::Utc::now())
                    .with_config(cfg, tmp.path().join("kb.toml")),
            );
            async move {
                let resp = get(
                    State(state),
                    Extension(Identity {
                        user: "u".to_string(),
                        source,
                    }),
                    Some(Extension(ConnectInfo(SocketAddr::from((
                        [127, 0, 0, 1],
                        5,
                    ))))),
                )
                .await
                .into_response();
                let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()
            }
        };
        let cfg = |toml: &str| kb_core::config::KbConfig::from_toml_str(toml).unwrap();
        // Absent: present and false, never omitted.
        let v = get_for(cfg(""), IdentitySource::Loopback).await;
        assert_eq!(
            v["guest"],
            serde_json::json!({"enabled": false, "admitted": false})
        );
        assert_eq!(v["terminal"]["enabled"], false);
        // Enabled in config (even unmounted): reflects the switch.
        let on = "[guest]\nenabled = true\n";
        let v = get_for(cfg(on), IdentitySource::Loopback).await;
        assert_eq!(
            v["guest"],
            serde_json::json!({"enabled": true, "admitted": true})
        );
        assert_eq!(v["terminal_admitted"], false, "the terminal is independent");
        let v = get_for(cfg(on), IdentitySource::Token).await;
        assert_eq!(
            v["guest"],
            serde_json::json!({"enabled": true, "admitted": false})
        );
        let both = "[guest]\nenabled = true\nrefuse_token_callers = false\n";
        let v = get_for(cfg(both), IdentitySource::Token).await;
        assert_eq!(
            v["guest"],
            serde_json::json!({"enabled": true, "admitted": true})
        );
        // Cross cases: each tier answers from its own switch alone.
        let v = get_for(
            cfg("[terminal]\nenabled = true\n"),
            IdentitySource::Loopback,
        )
        .await;
        assert_eq!(v["terminal"]["enabled"], true);
        assert_eq!(v["terminal_admitted"], true);
        assert_eq!(
            v["guest"],
            serde_json::json!({"enabled": false, "admitted": false}),
            "terminal on, guest off"
        );
        let v = get_for(cfg(on), IdentitySource::Loopback).await;
        assert_eq!(v["terminal"]["enabled"], false, "terminal off, guest on");
        assert_eq!(v["terminal_admitted"], false);
        assert_eq!(v["guest"]["admitted"], true);
        // Missing ConnectInfo fails closed.
        let state = Arc::new(
            KbHandles::new("t".to_string(), paths.clone(), chrono::Utc::now())
                .with_config(cfg(on), tmp.path().join("kb.toml")),
        );
        let resp = get(
            State(state),
            Extension(Identity {
                user: "u".to_string(),
                source: IdentitySource::Loopback,
            }),
            None,
        )
        .await
        .into_response();
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            v["guest"],
            serde_json::json!({"enabled": true, "admitted": false})
        );
    }

    #[test]
    fn terminal_admitted_token_escape_hatch() {
        // With `refuse_token_callers = false` the gate admits token
        // callers, so the probe does too.
        let peer = Some(IpAddr::from([127, 0, 0, 1]));
        assert!(terminal_admitted_for(
            true,
            peer,
            IdentitySource::Token,
            false
        ));
    }
}
