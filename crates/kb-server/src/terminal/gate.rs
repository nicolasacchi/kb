//! The terminal gate: enabled → Origin → intent → caller class, in that
//! order, run **in the handler**, not as router middleware.
//!
//! `origin_allowlist` skips GETs and passes an absent Origin (a
//! WebSocket upgrade is a GET, and a curl POST with no Origin passes);
//! the loopback bypass in `auth_bearer` admits any loopback caller and
//! agents run on loopback. Admission by `auth_bearer` is therefore
//! necessary, never sufficient: this gate fails closed on every axis
//! the middleware does not check.
//!
//! T12's WebSocket handler calls [`check_origin`] directly for the
//! upgrade (which also needs the ticket consumer); the REST handlers
//! call [`gate`] (mutations) or [`gate_read`] (every GET) first.

use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::middleware::{Identity, IdentitySource};
use crate::state::{KbHandles, OriginConfig};

/// `urn:kb:errors:terminal-origin-refused` — the Origin refusal.
pub(crate) const ERR_TERMINAL_ORIGIN_REFUSED: &str = "urn:kb:errors:terminal-origin-refused";
/// `urn:kb:errors:terminal-intent-required` — the intent refusal.
pub(crate) const ERR_TERMINAL_INTENT_REQUIRED: &str = "urn:kb:errors:terminal-intent-required";
/// `urn:kb:errors:terminal-token-refused` — the token-caller refusal.
pub(crate) const ERR_TERMINAL_TOKEN_REFUSED: &str = "urn:kb:errors:terminal-token-refused";
/// `urn:kb:errors:bad-request` — a malformed terminal request body or
/// an invalid terminal id.
pub(crate) const ERR_TERMINAL_BAD_REQUEST: &str = "urn:kb:errors:bad-request";
/// `urn:kb:errors:terminal-runner-unavailable` — the runner is down.
pub(crate) const ERR_TERMINAL_RUNNER_UNAVAILABLE: &str =
    "urn:kb:errors:terminal-runner-unavailable";
/// `urn:kb:errors:terminal-not-found` — the runner has no such
/// terminal.
pub(crate) const ERR_TERMINAL_NOT_FOUND: &str = "urn:kb:errors:terminal-not-found";
/// `urn:kb:errors:terminal-conflict` — the runner reports a conflict
/// (`blocked`, `grid-owned`, `paste-only`, `busy`, `busy-pty`,
/// `too-many-viewers`).
pub(crate) const ERR_TERMINAL_CONFLICT: &str = "urn:kb:errors:terminal-conflict";
/// `urn:kb:errors:terminal-refused` — the runner refuses the operation
/// (`multi-line-refused`).
pub(crate) const ERR_TERMINAL_REFUSED: &str = "urn:kb:errors:terminal-refused";
/// `urn:kb:errors:terminal-bad-reply` — anything else from the runner.
pub(crate) const ERR_TERMINAL_BAD_REPLY: &str = "urn:kb:errors:terminal-bad-reply";
/// `urn:kb:errors:payload-too-large` — a request body or paste text the
/// relay refuses before parsing (same urn as the rest of the daemon).
pub(crate) const ERR_TERMINAL_PAYLOAD_TOO_LARGE: &str = "urn:kb:errors:payload-too-large";
/// `urn:kb:errors:terminal-ticket-full` — the ticket table is full of
/// live tickets (429).
pub(crate) const ERR_TERMINAL_TICKET_FULL: &str = "urn:kb:errors:terminal-ticket-full";
/// `urn:kb:errors:terminal-ticket-unavailable` — the ticket mint
/// failed in the daemon (500).
pub(crate) const ERR_TERMINAL_TICKET_UNAVAILABLE: &str =
    "urn:kb:errors:terminal-ticket-unavailable";
/// `urn:kb:errors:term-blocked` — the bound session is blocked (409) (T13).
pub(crate) const ERR_TERM_BLOCKED: &str = "urn:kb:errors:term-blocked";
/// `urn:kb:errors:term-unbound` — no session is bound to the terminal, so
/// nobody knows whether it asks something; nothing was written (409).
pub(crate) const ERR_TERM_UNBOUND: &str = "urn:kb:errors:term-unbound";
/// `urn:kb:errors:term-prompt-changed` — the prompt an answer names is
/// not the one on the screen now; nothing was sent (409).
pub(crate) const ERR_TERM_PROMPT_CHANGED: &str = "urn:kb:errors:term-prompt-changed";
/// `urn:kb:errors:term-prompt-answered` — that prompt just got its answer
/// and is only still on the screen; nothing was sent (409).
pub(crate) const ERR_TERM_PROMPT_ANSWERED: &str = "urn:kb:errors:term-prompt-answered";
/// `urn:kb:errors:term-prompt-abridged` — the program shows only a part of
/// what it asks about, and the key does not refuse it; nothing was sent (409).
pub(crate) const ERR_TERM_PROMPT_ABRIDGED: &str = "urn:kb:errors:term-prompt-abridged";
/// `urn:kb:errors:term-just-typed` — somebody typed in the terminal a moment
/// ago, so its screen may be about to change; nothing was sent (409).
pub(crate) const ERR_TERM_JUST_TYPED: &str = "urn:kb:errors:term-just-typed";
/// `urn:kb:errors:term-screen-unread` — the screen could not be read to
/// check that; nothing was sent (409).
pub(crate) const ERR_TERM_SCREEN_UNREAD: &str = "urn:kb:errors:term-screen-unread";
/// `urn:kb:errors:terminal-config-locked` — a config write that would
/// change `[terminal]`, from a caller the terminal tier refuses (403).
pub(crate) const ERR_TERMINAL_CONFIG_LOCKED: &str = "urn:kb:errors:terminal-config-locked";
/// `urn:kb:errors:config-locked` — the same refusal for any other locked
/// config key, and for a key no caller may change over HTTP (403).
pub(crate) const ERR_CONFIG_LOCKED: &str = "urn:kb:errors:config-locked";

/// The SPA-only intent header. An INTENT marker, not an authorization:
/// kb has one trust tier and a local non-browser client can forge both
/// the Origin and this header, so what it buys is that a cross-origin
/// page cannot send a POST (the only CORS layer is GET-only) and an
/// agent holding a terminal id cannot type into a terminal without
/// having been told to. Copy of the `x-kb-visibility` precedent.
pub(crate) const TERMINAL_INTENT_HEADER: &str = "x-kb-intent";

/// True iff the request carries `X-Kb-Intent: <want>` (ASCII
/// case-insensitive, trimmed). Tier-neutral: the terminal tier asks for
/// `terminal`, the guest gate for `guest`; one tier's marker never satisfies
/// the other's.
pub(crate) fn intent_is(headers: &HeaderMap, want: &str) -> bool {
    headers
        .get(TERMINAL_INTENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(want))
}

/// True iff the request carries `X-Kb-Intent: terminal` (ASCII
/// case-insensitive, trimmed), so `Terminal` and `TERMINAL` also pass.
#[cfg(test)]
pub(crate) fn terminal_intent(headers: &HeaderMap) -> bool {
    intent_is(headers, "terminal")
}

/// The gate's caller-class step as a pure predicate (T13), shared with
/// the per-request `terminal_admitted` probes on identity and the card.
///
/// This is the identity-based step [`gate`] performs: the SPA is
/// authenticated by `Loopback` or the trusted-hop `Header`, while
/// scripts and agents carry `Token`/`Legacy` registry secrets.
/// `refuse_token_callers` (default `true`) is the operator escape hatch
/// for proxies that inject the shared token into every request — it is
/// the same flag the full gate reads from the terminal config. The
/// probe additionally fails closed on a missing peer (invariant #3).
pub(crate) fn caller_class_admitted(source: IdentitySource, refuse_token_callers: bool) -> bool {
    caller_class_verdict(source, refuse_token_callers).is_ok()
}

/// [`caller_class_admitted`] with the reason. No wildcard arm: a new
/// identity source must state its class here.
///
/// `Unauthenticated` (admitted to `/api` only by `KB_ALLOW_NO_AUTH=1`, from
/// another address) is refused whatever `refuse_token_callers` says. Nobody
/// vouched for that caller: a browser that came through the proxy carries
/// the identity header, so one without it may have gone around the proxy.
pub(crate) fn caller_class_verdict(
    source: IdentitySource,
    refuse_token_callers: bool,
) -> Result<(), GateRefusal> {
    match source {
        IdentitySource::Header | IdentitySource::Loopback => Ok(()),
        IdentitySource::Token | IdentitySource::Legacy if refuse_token_callers => {
            Err(GateRefusal::Token)
        }
        IdentitySource::Token | IdentitySource::Legacy => Ok(()),
        IdentitySource::Unauthenticated => Err(GateRefusal::Unauthenticated),
    }
}

/// The 403 for a config write that would change the locked `key` (a dotted
/// path) from a caller the terminal tier refuses.
///
/// The settings that decide who is trusted and what the daemon runs must
/// not be writable by the callers they keep out: otherwise a token caller
/// could turn the tier on, admit itself, and then use it. The route
/// (`routes::config::put`) decides which keys are locked and judges the
/// caller with [`caller_class_admitted`] under the LIVE
/// `refuse_token_callers`, never the submitted one. Origin and the intent
/// header play no part: the settings page does not send the terminal
/// intent.
pub(crate) fn config_locked(key: &str) -> Response<Body> {
    let urn = if key == "terminal" || key.starts_with("terminal.") {
        ERR_TERMINAL_CONFIG_LOCKED
    } else {
        ERR_CONFIG_LOCKED
    };
    Problem::response(
        urn,
        StatusCode::FORBIDDEN,
        "Forbidden",
        format!(
            "this caller may not change `{key}`. Edit kb.toml on the daemon's host and restart \
             the daemon, or save the change from a browser on that host"
        ),
    )
}

/// The 403 for a config write that would change `key`, which names a
/// program the daemon runs: no caller may set it over HTTP.
pub(crate) fn config_file_only(key: &str) -> Response<Body> {
    Problem::response(
        ERR_CONFIG_LOCKED,
        StatusCode::FORBIDDEN,
        "Forbidden",
        format!(
            "`{key}` is a command the daemon runs, so it cannot be changed here. Edit kb.toml \
             on the daemon's host and restart the daemon"
        ),
    )
}

/// Whether `origin` is acceptable for the terminal tier.
///
/// Accept ONLY exact equality with `cfg.parent_origin` (plain string
/// equality, no normalisation), or `http://H`/`https://H` where `H`
/// equals the request `Host` header exactly (a missing Host refuses).
/// Artifact origins and `KB_DEV_ORIGIN_ANY` are deliberately NOT
/// accepted — artifact subdomains run untrusted HTML and must never
/// reach the terminal tier.
///
/// T12's WS handler calls this same function at the upgrade.
pub(crate) fn check_origin(headers: &HeaderMap, cfg: &OriginConfig) -> Result<(), GateRefusal> {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .ok_or(GateRefusal::Origin)?;
    if origin == cfg.parent_origin {
        return Ok(());
    }
    if let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    {
        if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
            if rest == host {
                return Ok(());
            }
        }
    }
    Err(GateRefusal::Origin)
}

/// Why [`check_origin`] or [`gate`] refused a request. Typed so the
/// refusal mapping to a `problem+json` body stays in one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateRefusal {
    Origin,
    /// `Sec-Fetch-Site` was present and not `same-origin`/`none`
    /// ([`gate_read`] only). Same URN and status as [`GateRefusal::Origin`]
    /// (a cross-site fetch is an origin problem) but its own detail.
    SecFetchSite,
    Intent,
    Token,
    /// The caller presented no credential and is not on loopback. Same URN
    /// and status as [`GateRefusal::Token`] (the caller class) but its own
    /// detail, because the fix is a different one.
    Unauthenticated,
}

impl GateRefusal {
    pub(crate) fn urn(self) -> &'static str {
        match self {
            GateRefusal::Origin | GateRefusal::SecFetchSite => ERR_TERMINAL_ORIGIN_REFUSED,
            GateRefusal::Intent => ERR_TERMINAL_INTENT_REQUIRED,
            GateRefusal::Token | GateRefusal::Unauthenticated => ERR_TERMINAL_TOKEN_REFUSED,
        }
    }

    pub(crate) fn detail(self) -> &'static str {
        match self {
            GateRefusal::Origin => "terminal routes require an exact parent or same-host Origin",
            GateRefusal::SecFetchSite => {
                "terminal GET routes refuse a request whose Sec-Fetch-Site is not same-origin or none"
            }
            GateRefusal::Intent => "terminal routes require `X-Kb-Intent: terminal`",
            GateRefusal::Token => "token-authenticated callers are refused on terminal routes",
            GateRefusal::Unauthenticated => {
                "terminal routes need a loopback caller or the identity header from a trusted proxy"
            }
        }
    }
}

/// A bodiless 404 for a disabled terminal tier: no JSON, no
/// content-type, no header naming the feature — a disabled daemon
/// leaks nothing about the terminal tier. It still carries
/// `Cache-Control: no-store` like every other terminal response
/// (spec §5) — that header names no feature.
pub(crate) fn disabled() -> Response<Body> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

/// The typed `problem+json` body of every terminal refusal. Deliberately
/// a local helper: `middleware::forbidden` is private, and this module
/// must not move the wire-ratchet `json_sites` ceiling (hence no
/// `json!` here). Sets `content-type: application/problem+json` and
/// `cache-control: no-store`.
pub(crate) struct Problem {
    pub urn: &'static str,
    pub status: StatusCode,
    pub title: &'static str,
    pub detail: String,
    /// BPH-S2: a closed machine word naming why (the SPA branches on it, never
    /// on the sentence). Absent on every problem that has none.
    pub reason: Option<&'static str>,
}

#[derive(Serialize)]
struct ProblemBody {
    r#type: &'static str,
    title: &'static str,
    status: u16,
    detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

impl Problem {
    pub(crate) fn refusal(refusal: GateRefusal) -> Response<Body> {
        (Self {
            urn: refusal.urn(),
            status: StatusCode::FORBIDDEN,
            title: "Forbidden",
            detail: refusal.detail().to_string(),
            reason: None,
        })
        .into_response()
    }

    pub(crate) fn response(
        urn: &'static str,
        status: StatusCode,
        title: &'static str,
        detail: String,
    ) -> Response<Body> {
        Self {
            urn,
            status,
            title,
            detail,
            reason: None,
        }
        .into_response()
    }

    /// [`Problem::response`] with a closed machine `reason` word.
    pub(crate) fn response_with_reason(
        urn: &'static str,
        status: StatusCode,
        title: &'static str,
        detail: String,
        reason: &'static str,
    ) -> Response<Body> {
        Self {
            urn,
            status,
            title,
            detail,
            reason: Some(reason),
        }
        .into_response()
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response<Body> {
        let body = ProblemBody {
            r#type: self.urn,
            title: self.title,
            status: self.status.as_u16(),
            detail: self.detail,
            reason: self.reason,
        };
        let payload = serde_json::to_string(&body).unwrap_or_else(|_| "{}".to_string());
        let mut resp = (
            self.status,
            [(header::CONTENT_TYPE, "application/problem+json")],
            payload,
        )
            .into_response();
        resp.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
        resp
    }
}

/// The pure, tier-neutral verdict of a MUTATION gate, in this order: exact
/// Origin (absent fails closed), then `X-Kb-Intent: <intent>`, then the
/// caller class. The "tier enabled" step stays with each gate (it reads that
/// tier's own config and answers that tier's own refusal). The terminal
/// [`gate`] calls it with `"terminal"`; a later guest gate with `"guest"`.
pub(crate) fn mutation_verdict(
    headers: &HeaderMap,
    origin_cfg: &OriginConfig,
    source: IdentitySource,
    intent: &str,
    refuse_token_callers: bool,
) -> Result<(), GateRefusal> {
    check_origin(headers, origin_cfg)?;
    if !intent_is(headers, intent) {
        return Err(GateRefusal::Intent);
    }
    caller_class_verdict(source, refuse_token_callers)
}

/// The pure, tier-neutral verdict of a READ gate, in this order:
/// `X-Kb-Intent: <intent>` REQUIRED, an `Origin` that is exact when present,
/// `Sec-Fetch-Site` of `same-origin` or `none` when present, then the caller
/// class. See [`gate_read`] for why a same-origin GET carries no Origin.
pub(crate) fn read_verdict(
    headers: &HeaderMap,
    origin_cfg: &OriginConfig,
    source: IdentitySource,
    intent: &str,
    refuse_token_callers: bool,
) -> Result<(), GateRefusal> {
    if !intent_is(headers, intent) {
        return Err(GateRefusal::Intent);
    }
    if headers.contains_key(header::ORIGIN) {
        check_origin(headers, origin_cfg)?;
    }
    if let Some(site) = headers.get(SEC_FETCH_SITE) {
        let ok = site
            .to_str()
            .is_ok_and(|v| v == "same-origin" || v == "none");
        if !ok {
            return Err(GateRefusal::SecFetchSite);
        }
    }
    caller_class_verdict(source, refuse_token_callers)
}

/// The gate every terminal MUTATION calls first, in this order:
/// enabled → Origin → intent → caller class. Returns the refusal
/// response on the first failure; `Ok` means the handler may proceed.
/// The enabled check runs BEFORE anything else so a disabled daemon
/// leaks nothing. Every GET under `/api/terms` (list, read, history,
/// grid, media) uses [`gate_read`] instead.
pub(crate) async fn gate(
    state: &KbHandles,
    headers: &HeaderMap,
    identity: &Identity,
) -> Result<(), Response<Body>> {
    // 1. Enabled. A bodiless 404, deliberately unlike
    //    `dispatch::api_not_found` (problem+json) — the terminal tier
    //    must be invisible when off.
    let terminal = state.config.read().await.terminal.clone();
    if !terminal.enabled() {
        return Err(disabled());
    }

    // 2. Origin. T12's WS handler calls `check_origin` for the
    //    upgrade; REST shares it here. It does NOT call
    //    `origin_allowed`, so `KB_DEV_ORIGIN_ANY` stays closed (an
    //    artifact origin is refused by both). An absent Origin fails
    //    closed: a browser sends Origin on every POST, so absence
    //    means a non-browser caller.
    // 3. Intent, 4. Caller class. The SPA is authenticated by loopback or
    //    the trusted-hop identity header (`Loopback`/`Header`); scripts
    //    and agents carry bearer or registry tokens. Steps 2-4 are
    //    [`mutation_verdict`], shared with the `terminal_admitted` probes
    //    through [`caller_class_admitted`].
    mutation_verdict(
        headers,
        &state.origin,
        identity.source,
        "terminal",
        terminal.refuse_token_callers(),
    )
    .map_err(Problem::refusal)
}

/// `Sec-Fetch-Site` header name (a forbidden header: scripts cannot set it).
const SEC_FETCH_SITE: &str = "sec-fetch-site";

/// The ONE gate for every terminal GET (list, read, history, grid and the
/// media route). A same-origin `fetch()` GET carries no `Origin` header
/// (Fetch spec: Origin rides CORS-mode and non-GET/HEAD requests only), so
/// the mutation gate's "absent Origin fails closed" cannot apply. In order:
///
/// 1. the tier enabled, else a bodiless 404;
/// 2. `X-Kb-Intent: terminal` REQUIRED. A cross-site page cannot set it
///    without a CORS preflight, and the only CORS layer is GET-only for
///    simple requests, so a foreign page, an `<img src>` and a form cannot
///    send it;
/// 3. an `Origin` that is exact when present ([`check_origin`]; never the
///    artifact-suffix arm, never `KB_DEV_ORIGIN_ANY`);
/// 4. `Sec-Fetch-Site` of `same-origin` or `none` when present (the
///    browser sets it; scripts cannot);
/// 5. an admitted caller class ([`caller_class_verdict`]).
///
/// The loopback bypass does not apply. This loosens nothing for
/// mutations: every POST still uses [`gate`] and the WebSocket upgrade
/// still demands an exact Origin plus a ticket.
pub(crate) async fn gate_read(
    state: &KbHandles,
    headers: &HeaderMap,
    identity: &Identity,
) -> Result<(), Response<Body>> {
    let terminal = state.config.read().await.terminal.clone();
    if !terminal.enabled() {
        return Err(disabled());
    }
    read_verdict(
        headers,
        &state.origin,
        identity.source,
        "terminal",
        terminal.refuse_token_callers(),
    )
    .map_err(Problem::refusal)
}

/// The pure core of [`gate_browser_read`] after its enabled step.
fn browser_read_verdict(
    headers: &HeaderMap,
    origin_cfg: &OriginConfig,
    source: IdentitySource,
    refuse_token_callers: bool,
) -> Result<(), GateRefusal> {
    if headers.contains_key(header::ORIGIN) {
        check_origin(headers, origin_cfg)?;
    }
    let own = headers
        .get(SEC_FETCH_SITE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == "same-origin" || v == "none");
    if !own {
        return Err(GateRefusal::SecFetchSite);
    }
    caller_class_verdict(source, refuse_token_callers)
}

/// [`gate_read`] for what a browser asks for by itself: the manifest and the icons
/// of a window (`window_app`). No page script makes that request, so it cannot
/// carry `X-Kb-Intent`. In its place `Sec-Fetch-Site` is REQUIRED and not only
/// judged when present: a browser always sends it where an app can be installed
/// (https and localhost), and no page can set it. The other steps are the same.
pub(crate) async fn gate_browser_read(
    state: &KbHandles,
    headers: &HeaderMap,
    identity: &Identity,
) -> Result<(), Response<Body>> {
    let terminal = state.config.read().await.terminal.clone();
    if !terminal.enabled() {
        return Err(disabled());
    }
    browser_read_verdict(
        headers,
        &state.origin,
        identity.source,
        terminal.refuse_token_callers(),
    )
    .map_err(Problem::refusal)
}

/// Why [`gate_navigation`] refused. The share-target route maps every
/// variant to one redirect reason, so nothing here names the tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavRefusal {
    Disabled,
    Origin,
    /// Any refused caller class ([`caller_class_admitted`]).
    Token,
}

/// The pure core of [`gate_navigation`]: enabled, then an exact PRESENT
/// Origin, then the caller class. No intent step.
pub(crate) fn navigation_verdict(
    enabled: bool,
    headers: &HeaderMap,
    origin_cfg: &OriginConfig,
    source: IdentitySource,
    refuse_token_callers: bool,
) -> Result<(), NavRefusal> {
    if !enabled {
        return Err(NavRefusal::Disabled);
    }
    check_origin(headers, origin_cfg).map_err(|_| NavRefusal::Origin)?;
    if !caller_class_admitted(source, refuse_token_callers) {
        return Err(NavRefusal::Token);
    }
    Ok(())
}

/// The gate for a browser NAVIGATION that writes (the Web Share Target
/// POST): [`gate`] minus the intent step, because a form navigation cannot
/// carry `X-Kb-Intent`. What keeps CSRF out is the Origin step: a browser
/// sends `Origin` on every cross-site form POST, so a foreign page is
/// refused, and an absent Origin fails closed. Same exact-Origin rule as
/// [`gate`] (no artifact-suffix arm, no `KB_DEV_ORIGIN_ANY`), no loopback
/// bypass, token callers refused per `refuse_token_callers`.
pub(crate) async fn gate_navigation(
    state: &KbHandles,
    headers: &HeaderMap,
    identity: &Identity,
) -> Result<(), NavRefusal> {
    let terminal = state.config.read().await.terminal.clone();
    navigation_verdict(
        terminal.enabled(),
        headers,
        &state.origin,
        identity.source,
        terminal.refuse_token_callers(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browsers_own_read_needs_its_site_and_no_intent() {
        let cfg = cfg();
        let asks = |site: Option<&str>, origin: Option<&str>| {
            let mut h = headers(origin, Some("h:1"));
            if let Some(site) = site {
                h.insert(SEC_FETCH_SITE, site.parse().unwrap());
            }
            h
        };
        let verdict = |h: &HeaderMap, source| browser_read_verdict(h, &cfg, source, true);
        for source in [IdentitySource::Loopback, IdentitySource::Header] {
            for site in ["same-origin", "none"] {
                assert_eq!(verdict(&asks(Some(site), None), source), Ok(()));
            }
            let own = asks(Some("same-origin"), Some("http://h:1"));
            assert_eq!(verdict(&own, source), Ok(()));
            // An absent site is refused: nothing else says who asks.
            for site in [None, Some("cross-site"), Some("same-site")] {
                let refused = verdict(&asks(site, None), source);
                assert_eq!(refused, Err(GateRefusal::SecFetchSite), "{site:?}");
            }
            let foreign = asks(Some("same-origin"), Some("https://evil.example"));
            assert_eq!(verdict(&foreign, source), Err(GateRefusal::Origin));
        }
        let own = asks(Some("same-origin"), None);
        for (source, why) in [
            (IdentitySource::Token, GateRefusal::Token),
            (IdentitySource::Legacy, GateRefusal::Token),
            (
                IdentitySource::Unauthenticated,
                GateRefusal::Unauthenticated,
            ),
        ] {
            assert_eq!(verdict(&own, source), Err(why));
        }
    }

    #[test]
    fn navigation_verdict_table_needs_no_intent() {
        let cfg = cfg();
        let same = headers(Some("http://h:1"), Some("h:1"));
        let foreign = headers(Some("https://evil.example"), Some("h:1"));
        let none = headers(None, Some("h:1"));
        let ok = IdentitySource::Loopback;
        assert_eq!(navigation_verdict(true, &same, &cfg, ok, true), Ok(()));
        assert_eq!(
            navigation_verdict(true, &same, &cfg, IdentitySource::Header, true),
            Ok(())
        );
        assert_eq!(
            navigation_verdict(false, &same, &cfg, ok, true),
            Err(NavRefusal::Disabled)
        );
        // Disabled wins over every later refusal.
        assert_eq!(
            navigation_verdict(false, &none, &cfg, IdentitySource::Token, true),
            Err(NavRefusal::Disabled)
        );
        assert_eq!(
            navigation_verdict(true, &foreign, &cfg, ok, true),
            Err(NavRefusal::Origin)
        );
        assert_eq!(
            navigation_verdict(true, &none, &cfg, ok, true),
            Err(NavRefusal::Origin)
        );
        for src in [IdentitySource::Token, IdentitySource::Legacy] {
            assert_eq!(
                navigation_verdict(true, &same, &cfg, src, true),
                Err(NavRefusal::Token)
            );
            // The operator escape hatch admits them, as for `gate`.
            assert_eq!(navigation_verdict(true, &same, &cfg, src, false), Ok(()));
        }
        // The escape hatch is for tokens: no credential at all stays refused.
        for refuse in [true, false] {
            assert_eq!(
                navigation_verdict(true, &same, &cfg, IdentitySource::Unauthenticated, refuse),
                Err(NavRefusal::Token)
            );
        }
        // The artifact-suffix origin stays closed.
        let art = headers(Some("http://x.artifacts.localhost"), Some("h:1"));
        assert_eq!(
            navigation_verdict(true, &art, &cfg, ok, true),
            Err(NavRefusal::Origin)
        );
        // No intent header is consulted: every Ok above carried none.
        assert!(!terminal_intent(&same));
    }

    fn cfg() -> OriginConfig {
        OriginConfig {
            artifact_host_suffix: ".artifacts.localhost".to_string(),
            parent_origin: "http://localhost:4000".to_string(),
            trusted_proxies: crate::state::TrustedProxies::default(),
            hostnames: std::sync::Arc::new(Vec::new()),
            addr_host: None,
            reader_host: None,
            guest_host: None,
        }
    }

    fn headers(origin: Option<&str>, host: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(o) = origin {
            h.insert(header::ORIGIN, o.parse().unwrap());
        }
        if let Some(hh) = host {
            h.insert(header::HOST, hh.parse().unwrap());
        }
        h
    }

    /// GCONF - the tier-neutral verdicts: same order of checks as the
    /// terminal gate always had (mutation: Origin, intent, caller class;
    /// read: intent, Origin when present, Sec-Fetch-Site, caller class), and
    /// one tier's intent never satisfies the other's.
    #[test]
    fn mutation_verdict_checks_origin_then_intent_then_caller() {
        let c = cfg();
        let mut ok = headers(Some("http://localhost:4000"), Some("x"));
        ok.insert(TERMINAL_INTENT_HEADER, "terminal".parse().unwrap());
        let hdr = IdentitySource::Header;
        assert_eq!(mutation_verdict(&ok, &c, hdr, "terminal", true), Ok(()));
        // Origin is checked FIRST, whatever else is wrong.
        let mut bad_origin = headers(Some("https://evil.example"), Some("x"));
        assert_eq!(
            mutation_verdict(&bad_origin, &c, IdentitySource::Token, "terminal", true),
            Err(GateRefusal::Origin)
        );
        bad_origin.insert(TERMINAL_INTENT_HEADER, "terminal".parse().unwrap());
        assert_eq!(
            mutation_verdict(&bad_origin, &c, hdr, "terminal", true),
            Err(GateRefusal::Origin)
        );
        // Then intent, before the caller class.
        let no_intent = headers(Some("http://localhost:4000"), Some("x"));
        assert_eq!(
            mutation_verdict(&no_intent, &c, IdentitySource::Token, "terminal", true),
            Err(GateRefusal::Intent)
        );
        // Then the caller class; the escape hatch admits a token caller.
        assert_eq!(
            mutation_verdict(&ok, &c, IdentitySource::Token, "terminal", true),
            Err(GateRefusal::Token)
        );
        assert_eq!(
            mutation_verdict(&ok, &c, IdentitySource::Token, "terminal", false),
            Ok(())
        );
        // The intent is the tier's own.
        assert_eq!(
            mutation_verdict(&ok, &c, hdr, "guest", true),
            Err(GateRefusal::Intent)
        );
        let mut g = headers(Some("http://localhost:4000"), Some("x"));
        g.insert(TERMINAL_INTENT_HEADER, " Guest ".parse().unwrap());
        assert_eq!(mutation_verdict(&g, &c, hdr, "guest", true), Ok(()));
        assert_eq!(
            mutation_verdict(&g, &c, hdr, "terminal", true),
            Err(GateRefusal::Intent)
        );
    }

    #[test]
    fn read_verdict_checks_intent_then_origin_then_site_then_caller() {
        let c = cfg();
        let hdr = IdentitySource::Header;
        let with = |origin: Option<&str>, intent: Option<&str>, site: Option<&str>| {
            let mut h = headers(origin, Some("x"));
            if let Some(i) = intent {
                h.insert(TERMINAL_INTENT_HEADER, i.parse().unwrap());
            }
            if let Some(s) = site {
                h.insert(SEC_FETCH_SITE, s.parse().unwrap());
            }
            h
        };
        // A same-origin GET carries no Origin and still passes.
        assert_eq!(
            read_verdict(
                &with(None, Some("terminal"), None),
                &c,
                hdr,
                "terminal",
                true
            ),
            Ok(())
        );
        // Intent first, whatever else is wrong.
        assert_eq!(
            read_verdict(
                &with(Some("https://evil.example"), None, Some("cross-site")),
                &c,
                IdentitySource::Token,
                "terminal",
                true
            ),
            Err(GateRefusal::Intent)
        );
        // A present Origin must be exact, and is checked before the site.
        assert_eq!(
            read_verdict(
                &with(
                    Some("https://evil.example"),
                    Some("terminal"),
                    Some("cross-site")
                ),
                &c,
                hdr,
                "terminal",
                true
            ),
            Err(GateRefusal::Origin)
        );
        for site in ["same-origin", "none"] {
            assert_eq!(
                read_verdict(
                    &with(None, Some("terminal"), Some(site)),
                    &c,
                    hdr,
                    "terminal",
                    true
                ),
                Ok(())
            );
        }
        assert_eq!(
            read_verdict(
                &with(None, Some("terminal"), Some("same-site")),
                &c,
                IdentitySource::Token,
                "terminal",
                true
            ),
            Err(GateRefusal::SecFetchSite)
        );
        assert_eq!(
            read_verdict(
                &with(None, Some("terminal"), None),
                &c,
                IdentitySource::Legacy,
                "terminal",
                true
            ),
            Err(GateRefusal::Token)
        );
        assert_eq!(
            read_verdict(&with(None, Some("terminal"), None), &c, hdr, "guest", true),
            Err(GateRefusal::Intent)
        );
    }

    // invariant:4 the terminal tier refuses a caller nobody vouched for
    #[test]
    fn caller_class_table_refuses_an_unauthenticated_caller_always() {
        use IdentitySource::{Header, Legacy, Loopback, Token, Unauthenticated};
        for (source, refuse, want) in [
            (Header, true, Ok(())),
            (Header, false, Ok(())),
            (Loopback, true, Ok(())),
            (Loopback, false, Ok(())),
            (Token, true, Err(GateRefusal::Token)),
            (Token, false, Ok(())),
            (Legacy, true, Err(GateRefusal::Token)),
            (Legacy, false, Ok(())),
            (Unauthenticated, true, Err(GateRefusal::Unauthenticated)),
            (Unauthenticated, false, Err(GateRefusal::Unauthenticated)),
        ] {
            assert_eq!(
                caller_class_verdict(source, refuse),
                want,
                "{source:?} {refuse}"
            );
            assert_eq!(caller_class_admitted(source, refuse), want.is_ok());
        }
        // Both gates reach it, with every other step satisfied.
        let mut h = headers(Some("http://localhost:4000"), Some("x"));
        h.insert(TERMINAL_INTENT_HEADER, "terminal".parse().unwrap());
        for refuse in [true, false] {
            assert_eq!(
                mutation_verdict(&h, &cfg(), Unauthenticated, "terminal", refuse),
                Err(GateRefusal::Unauthenticated)
            );
            assert_eq!(
                read_verdict(&h, &cfg(), Unauthenticated, "terminal", refuse),
                Err(GateRefusal::Unauthenticated)
            );
        }
        assert_eq!(GateRefusal::Unauthenticated.urn(), GateRefusal::Token.urn());
        assert_ne!(
            GateRefusal::Unauthenticated.detail(),
            GateRefusal::Token.detail()
        );
    }

    /// From the peer to the caller class, for a proxy listed on another
    /// address: its identity header passes, the same request without the
    /// header does not, and an unlisted peer's header is worth nothing.
    #[test]
    fn a_listed_proxy_passes_the_caller_class_only_with_the_identity_header() {
        use crate::middleware::{is_loopback_origin, peer_is_trusted, resolve_identity};
        let auth = crate::state::AuthConfig::default();
        let proxy: std::net::IpAddr = "172.17.0.1".parse().unwrap();
        let outsider: std::net::IpAddr = "203.0.113.9".parse().unwrap();
        let listed = [proxy];
        let class = |peer: std::net::IpAddr, user: Option<&str>| {
            let mut h = HeaderMap::new();
            h.insert("x-forwarded-for", "203.0.113.9".parse().unwrap());
            if let Some(u) = user {
                h.insert("remote-user", u.parse().unwrap());
            }
            let id = resolve_identity(
                &auth,
                peer_is_trusted(Some(peer), &listed),
                is_loopback_origin(Some(peer), &h, &listed),
                &h,
            );
            caller_class_verdict(id.source, true)
        };
        assert_eq!(class(proxy, Some("alice")), Ok(()));
        assert_eq!(class(proxy, None), Err(GateRefusal::Unauthenticated));
        assert_eq!(
            class(outsider, Some("alice")),
            Err(GateRefusal::Unauthenticated)
        );
    }

    #[test]
    fn check_origin_table() {
        let cfg = cfg();
        // Absent Origin → refuse.
        assert_eq!(
            check_origin(&headers(None, Some("x")), &cfg),
            Err(GateRefusal::Origin)
        );
        // Foreign origin → refuse.
        assert_eq!(
            check_origin(&headers(Some("https://evil.example"), Some("x")), &cfg),
            Err(GateRefusal::Origin)
        );
        // Artifact-suffix origin → refuse.
        assert_eq!(
            check_origin(
                &headers(Some("http://x.artifacts.localhost"), Some("x")),
                &cfg
            ),
            Err(GateRefusal::Origin)
        );
        // Parent origin → ok.
        assert!(check_origin(&headers(Some("http://localhost:4000"), Some("x")), &cfg).is_ok());
        // Same Host as the Origin's authority → ok.
        assert!(check_origin(
            &headers(Some("http://127.0.0.1:4000"), Some("127.0.0.1:4000")),
            &cfg
        )
        .is_ok());
        // An Origin whose authority is not the Host → refuse.
        assert_eq!(
            check_origin(
                &headers(Some("http://127.0.0.1:4000"), Some("other.example")),
                &cfg
            ),
            Err(GateRefusal::Origin)
        );
        // Missing Host → refuse.
        assert_eq!(
            check_origin(&headers(Some("http://127.0.0.1:4000"), None), &cfg),
            Err(GateRefusal::Origin)
        );
    }

    #[test]
    fn origin_check_ignores_kb_dev_origin_any() {
        // The dev convenience must never open the terminal tier. Set,
        // check, restore. (nextest isolates processes; set_var is the
        // edition-2021 shape.)
        let cfg = cfg();
        let orig = std::env::var_os("KB_DEV_ORIGIN_ANY");
        std::env::set_var("KB_DEV_ORIGIN_ANY", "1");
        let refused = check_origin(
            &headers(Some("http://localhost:9999"), Some("other.example")),
            &cfg,
        );
        match orig {
            Some(v) => std::env::set_var("KB_DEV_ORIGIN_ANY", v),
            None => std::env::remove_var("KB_DEV_ORIGIN_ANY"),
        }
        assert_eq!(refused, Err(GateRefusal::Origin));
    }

    #[test]
    fn sec_fetch_site_refusal_shares_the_origin_urn_with_its_own_detail() {
        assert_eq!(GateRefusal::SecFetchSite.urn(), GateRefusal::Origin.urn());
        assert_ne!(
            GateRefusal::SecFetchSite.detail(),
            GateRefusal::Origin.detail()
        );
        assert!(GateRefusal::SecFetchSite
            .detail()
            .contains("Sec-Fetch-Site"));
    }

    #[test]
    fn non_utf8_origin_is_refused() {
        let mut h = HeaderMap::new();
        h.insert(
            header::ORIGIN,
            header::HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap(),
        );
        h.insert(header::HOST, "x".parse().unwrap());
        assert_eq!(check_origin(&h, &cfg()), Err(GateRefusal::Origin));
    }

    #[tokio::test]
    async fn a_config_refusal_names_the_key_and_where_to_change_it() {
        let cases = [
            (
                config_locked("terminal.exec"),
                ERR_TERMINAL_CONFIG_LOCKED,
                "terminal.exec",
            ),
            (
                config_locked("terminal"),
                ERR_TERMINAL_CONFIG_LOCKED,
                "terminal",
            ),
            (
                config_locked("server.addr"),
                ERR_CONFIG_LOCKED,
                "server.addr",
            ),
            // A corpus or project may be called like the section.
            (
                config_locked("kb.terminal"),
                ERR_CONFIG_LOCKED,
                "kb.terminal",
            ),
            (
                config_file_only("backup.remote_cmd"),
                ERR_CONFIG_LOCKED,
                "backup.remote_cmd",
            ),
        ];
        for (resp, urn, key) in cases {
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{key}");
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["type"], urn, "{key}");
            let detail = body["detail"].as_str().unwrap();
            assert!(detail.contains(&format!("`{key}`")), "{detail}");
            assert!(detail.contains("kb.toml"), "{detail}");
        }
    }

    #[test]
    fn terminal_intent_table() {
        for v in ["terminal", "Terminal", "TERMINAL", "  terminal  "] {
            let mut h = HeaderMap::new();
            h.insert(TERMINAL_INTENT_HEADER, v.parse().unwrap());
            assert!(terminal_intent(&h), "{v} must pass");
        }
        for v in ["nope", "", "terminal2"] {
            let mut h = HeaderMap::new();
            h.insert(TERMINAL_INTENT_HEADER, v.parse().unwrap());
            assert!(!terminal_intent(&h), "{v} must fail");
        }
        assert!(!terminal_intent(&HeaderMap::new()));
    }
}
