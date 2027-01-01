//! Tiny HTTP client helpers — auto-detect daemon, build search URLs.

use anyhow::{Context, Result};
use std::time::Duration;

const DEFAULT_DAEMON: &str = "http://127.0.0.1:4000";

/// Try the configured (or default) daemon's `/api/identity` endpoint with a
/// short timeout. Returns the daemon URL if reachable, else None.
pub async fn detect_daemon(explicit: Option<&str>, bearer: Option<&str>) -> Option<String> {
    let candidate = explicit.unwrap_or(DEFAULT_DAEMON).to_string();
    // Send the bearer: against an auth-on daemon reached over a non-loopback
    // hop (e.g. a published Docker port), an unauthenticated probe gets 401
    // and the caller would wrongly conclude the daemon is down.
    let client = client_with_exact_timeout(Duration::from_millis(500), bearer).ok()?;
    let url = format!("{candidate}/api/identity");
    match client.get(&url).send().await {
        Ok(r) if r.status().is_success() => Some(candidate),
        _ => None,
    }
}

/// How long [`find_daemon`] waits for a daemon that is there and busy.
const FIND_WAIT: Duration = Duration::from_secs(5);

/// The address of the daemon that answers, or the sentence that says why there
/// is none. Nobody listening and no answer in time are two things: a daemon that
/// was just started is slow while its disk is busy.
pub(crate) async fn find_daemon(
    explicit: Option<&str>,
    bearer: Option<&str>,
) -> std::result::Result<String, String> {
    find_daemon_within(explicit, bearer, FIND_WAIT).await
}

async fn find_daemon_within(
    explicit: Option<&str>,
    bearer: Option<&str>,
    wait: Duration,
) -> std::result::Result<String, String> {
    let base = explicit.unwrap_or(DEFAULT_DAEMON);
    let client = client_with_exact_timeout(wait, bearer).map_err(|e| e.to_string())?;
    match client.get(format!("{base}/api/identity")).send().await {
        Ok(r) if r.status().is_success() => Ok(base.to_string()),
        Ok(r) => Err(format!(
            "daemon at {base} answered HTTP {}; check the address and the token",
            r.status().as_u16()
        )),
        Err(e) => Err(no_answer(&e, base, wait.as_secs())),
    }
}

/// What a request that got no answer says about the daemon at `base`.
pub(crate) fn no_answer(e: &reqwest::Error, base: &str, secs: u64) -> String {
    match transport_kind(e) {
        TransportKind::Timeout => late(base, secs),
        _ if base == DEFAULT_DAEMON => {
            format!("daemon at {base} not reachable; start it with `kb daemon`")
        }
        _ => format!("daemon at {base} not reachable"),
    }
}

/// The daemon is there and did not answer in time.
pub(crate) fn late(base: &str, secs: u64) -> String {
    format!(
        "kb at {base} did not answer in {secs} seconds; it may just have started, \
         so try again in a moment"
    )
}

/// The daemon a verb was pointed at, and the token that may go there.
pub(crate) struct Address {
    /// `None`: the default one.
    pub daemon: Option<String>,
    pub bearer: Option<String>,
    /// The token was kept back.
    pub withheld: bool,
}

impl Address {
    /// The `--daemon` of the commands that are printed. An address the token was
    /// kept from is not in them: one that is typed gets the token.
    pub(crate) fn in_commands(&self) -> Option<&str> {
        self.daemon.as_deref().filter(|_| !self.withheld)
    }
}

/// `--daemon`, then `KB_DAEMON_URL`, then the default.
pub(crate) fn daemon_address(flag: Option<&str>, bearer: Option<&str>) -> Address {
    let env = std::env::var("KB_DAEMON_URL").ok();
    let stored = crate::commands::token::token_path()
        .ok()
        .and_then(|token| std::fs::read_to_string(token.with_file_name("daemon-url")).ok());
    choose_address(flag, env.as_deref(), stored.as_deref(), bearer)
}

/// The token goes to an address of the environment by the rule of the hooks
/// (`hook_daemon_init` in plugins/kb-memory/hooks/kb-hook-lib.sh): a repository
/// can set a variable, so only to this host or to the address in `stored`, the
/// file `daemon-url` beside the token. `--daemon` was typed and needs no rule.
fn choose_address(
    flag: Option<&str>,
    env: Option<&str>,
    stored: Option<&str>,
    bearer: Option<&str>,
) -> Address {
    let base = |url: &str| url.trim().trim_end_matches('/').to_string();
    let bearer = bearer.map(str::to_string);
    let plain = |daemon| Address {
        daemon,
        bearer: bearer.clone(),
        withheld: false,
    };
    if let Some(flag) = flag {
        return plain(Some(flag.to_string()));
    }
    let url = env.map(base).unwrap_or_default();
    if url.is_empty() || url == DEFAULT_DAEMON {
        return plain(None);
    }
    let stored = stored.and_then(|text| text.lines().next()).map(base);
    if crate::term_lane::acceptable(&url) || stored.as_ref() == Some(&url) {
        return plain(Some(url));
    }
    Address {
        daemon: Some(url),
        withheld: bearer.is_some(),
        bearer: None,
    }
}

pub fn client_with_timeout(secs: u64) -> Result<reqwest::Client> {
    client_with_timeout_and_bearer(secs, None)
}

/// Build a reqwest client with timeout + optional bearer auth header.
/// Centralised so every CLI verb that talks to the daemon authenticates
/// the same way; deep-review K6 surfaced that `search`, `status`, `atlas`,
/// and `comments` verbs were all sending bareheaded requests, breaking
/// `kb` against an auth-on remote daemon. Self-host docs claimed they
/// worked.
pub fn client_with_timeout_and_bearer(secs: u64, bearer: Option<&str>) -> Result<reqwest::Client> {
    // MI test-hardening (2026-08) — every call site hardcodes a timeout sized
    // for a healthy, unloaded daemon; under host I/O contention an
    // integration test can trip it while the daemon is merely slow. This
    // narrowly-scoped override is honoured ONLY when a test sets
    // `KB_TEST_HTTP_TIMEOUT_SECS` on the spawned `kb` subprocess's own env
    // (see `kb-cli/tests/common/mod.rs::http_timeout_secs`) — unset in every
    // real invocation, so production's snappy-failure defaults are untouched.
    let secs = std::env::var("KB_TEST_HTTP_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(secs);
    client_with_exact_timeout(Duration::from_secs(secs), bearer)
}

/// The production client builder (identity header, bearer, timeout) with NO
/// env override. [`client_with_timeout_and_bearer`] is this plus the test-only
/// `KB_TEST_HTTP_TIMEOUT_SECS` hook; tests that need a sub-second timeout
/// through the real header/bearer path call this directly rather than
/// mutating process-global env.
pub(crate) fn client_with_exact_timeout(
    timeout: Duration,
    bearer: Option<&str>,
) -> Result<reqwest::Client> {
    build_client(Some(timeout), bearer, false)
}

/// For `/api/events`: the same headers and NO request timeout, because the
/// stream stays open for as long as the caller follows it.
pub(crate) fn client_for_events(bearer: Option<&str>) -> Result<reqwest::Client> {
    build_client(None, bearer, false)
}

/// [`client_with_timeout_and_bearer`] for a request that may carry
/// transcript-composed text. The loopback check in `recall_ctx` inspects the
/// URL string, not the connection, so for a loopback `daemon` URL this client
/// ALSO ignores `HTTP_PROXY`/`ALL_PROXY` (no proxy) and refuses to follow any
/// redirect: the text can only go to the daemon at that address. A
/// non-loopback URL gets the ordinary client (the caller already dropped the
/// transcript text in that case).
pub fn client_for_daemon(
    secs: u64,
    bearer: Option<&str>,
    daemon_url: &str,
) -> Result<reqwest::Client> {
    if !crate::commands::recall_ctx::is_loopback_url(daemon_url) {
        return client_with_timeout_and_bearer(secs, bearer);
    }
    let secs = std::env::var("KB_TEST_HTTP_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(secs);
    build_client(Some(Duration::from_secs(secs)), bearer, true)
}

fn build_client(
    timeout: Option<Duration>,
    bearer: Option<&str>,
    isolate: bool,
) -> Result<reqwest::Client> {
    let mut headers = reqwest::header::HeaderMap::new();
    // M6: every kb-cli request advertises itself as a first-party
    // client so the daemon's Origin-allowlist middleware lets the
    // Origin-less POST through. Cross-site browser forms can't spoof
    // this header. The daemon's usage counts also tell the `kb` command
    // from other programs by it.
    headers.insert(
        "X-Requested-By",
        reqwest::header::HeaderValue::from_static("kb-cli"),
    );
    if let Some(token) = bearer {
        let value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
            .context("bearer token contained an invalid header byte")?;
        headers.insert(reqwest::header::AUTHORIZATION, value);
    }
    let mut b = reqwest::Client::builder().default_headers(headers);
    if let Some(timeout) = timeout {
        b = b.timeout(timeout);
    }
    if isolate {
        b = b.no_proxy().redirect(reqwest::redirect::Policy::none());
    }
    b.build().context("reqwest client")
}

/// Exchange OAuth2 `client_credentials` for an access token (RFC 6749
/// §4.4). `kb pull` uses this to authenticate to a kb instance fronted
/// by Authelia's OIDC bearer-authz gate: the returned `authelia_at_…`
/// access token is presented as `Authorization: Bearer …`, which
/// Authelia's forward-auth validates before Traefik rewrites the header
/// with the daemon's own token. Authenticates via `client_secret_basic`
/// (HTTP Basic) and requests `scope`.
///
/// `audience` is required: Authelia's bearer-authz denies a token whose
/// audience doesn't prefix-match the requested URL, and for the
/// `client_credentials` grant the audience is only granted when
/// explicitly requested. Pass the kb origin (e.g. `https://kb.example.com`).
pub async fn fetch_oauth_token(
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    scope: &str,
    audience: &str,
) -> Result<String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .context("reqwest client (oauth)")?;
    let resp = client
        .post(token_url)
        .basic_auth(client_id, Some(client_secret))
        .form(&[
            ("grant_type", "client_credentials"),
            ("scope", scope),
            ("audience", audience),
        ])
        .send()
        .await
        .with_context(|| format!("POST {token_url}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("token endpoint {token_url}: HTTP {status} — {body}");
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .with_context(|| format!("parse token JSON from {token_url}"))?;
    body.get("access_token")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("token endpoint {token_url}: response had no access_token"))
}

/// L1 — `GET /api/kb/{kb}/lookup?q=<input>`. Returns the raw JSON
/// response so callers (`kb find`, the comments `--path` resolver)
/// can branch on the `kind` field without sharing a Rust type with
/// the server.
///
/// Errors surface transport/HTTP failures; a `200 not_found` is NOT
/// an error here — the caller inspects the JSON to decide.
pub async fn get_lookup(
    daemon: Option<&str>,
    kb: &str,
    q: &str,
    bearer: Option<&str>,
) -> Result<serde_json::Value> {
    let base = daemon.unwrap_or(DEFAULT_DAEMON).trim_end_matches('/');
    let url = format!("{base}/api/kb/{}/lookup", encode_path_segment(kb),);
    let client = client_with_timeout_and_bearer(5, bearer)?;
    let resp = client
        .get(&url)
        .query(&[("q", q)])
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("lookup {url}: HTTP {status} — {body}");
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .with_context(|| format!("parse JSON from {url}"))?;
    Ok(body)
}

/// Resolve a positional `<id-or-path>` to a 12-hex artifact id. A bare
/// 12-hex id is used as-is (no round-trip); anything else is resolved via
/// `/lookup` (source-relative path, then unique filename; an ambiguous one
/// lists the candidates). Shared by `kb get`, `kb cat` and `kb download`;
/// mirrors `comments.rs::resolve_target`.
pub async fn resolve_artifact_id(
    kb: &str,
    target: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<String> {
    let (id, _) = resolve_artifact_id_noting_move(kb, target, daemon, bearer).await?;
    Ok(id)
}

/// [`resolve_artifact_id`] plus `true` when `target` is the path of a document
/// that is somewhere else now: `/lookup` follows moves, which a verb that
/// deletes must not do.
pub async fn resolve_artifact_id_noting_move(
    kb: &str,
    target: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<(String, bool)> {
    if is_hex12(target) {
        return Ok((target.to_string(), false));
    }
    let body = get_lookup(daemon, kb, target, bearer).await?;
    let kind = body
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    match kind {
        "exact" | "unique_suffix" => {
            let id = body
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("lookup response missing `id`"))?;
            // `exact` is an id, the path itself, a ticket (marked), or a move.
            let rel = body.get("source_relative").and_then(|v| v.as_str());
            let moved = kind == "exact"
                && body.get("match").is_none()
                && rel != Some(plain_rel(target).as_str());
            Ok((id.to_string(), moved))
        }
        "ambiguous" => {
            let candidates = body
                .get("candidates")
                .and_then(|v| v.as_array())
                .map(|a| a.as_slice())
                .unwrap_or(&[]);
            let mut msg = format!(
                "{target:?} matched {} artifacts in {kb}; pick one:\n",
                candidates.len()
            );
            for c in candidates {
                let id = c.get("id").and_then(|v| v.as_str()).unwrap_or("?");
                let rel = c
                    .get("source_relative")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?");
                msg.push_str(&format!("  {id}  {rel}\n"));
            }
            Err(anyhow::anyhow!(msg))
        }
        "not_found" => Err(anyhow::anyhow!("{target:?} matched no artifact in {kb}")),
        other => Err(anyhow::anyhow!(
            "lookup returned unknown kind {other:?}: {body}"
        )),
    }
}

/// A source-relative path without a leading `/` and without `.` parts.
fn plain_rel(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let parts: Vec<&str> = path
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    parts.join("/")
}

pub fn is_hex12(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// L1 — resolve `--kb` to a concrete name. When `--kb` is supplied
/// returns it verbatim; otherwise hits `/api/kbs` and uses the only
/// configured kb (errors if 0 or 2+).
pub async fn resolve_default_kb(
    explicit: Option<&str>,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<String> {
    if let Some(k) = explicit {
        return Ok(k.to_string());
    }
    let base = daemon.unwrap_or(DEFAULT_DAEMON).trim_end_matches('/');
    // Only the NAME of the single configured kb is read: the config-only
    // listing, not the per-corpus row-count fan-out.
    let url = format!("{base}/api/kbs?counts=false");
    let client = client_with_timeout_and_bearer(5, bearer)?;
    let resp = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    let body: serde_json::Value = resp
        .error_for_status()?
        .json()
        .await
        .with_context(|| format!("parse JSON from {url}"))?;
    let kbs = body
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("GET {url}: expected an array"))?;
    match kbs.len() {
        0 => anyhow::bail!("no kbs configured"),
        1 => Ok(kbs[0]["name"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("kb without `name`"))?
            .to_string()),
        n => anyhow::bail!(
            "{n} kbs configured ({}): pass --kb to pick one",
            kb_name_list(kbs.iter().map(|k| &k["name"]))
        ),
    }
}

/// How to choose the corpus of the desk, for every message that misses it.
pub(crate) const SET_DESK_KB: &str = "write `desk_kb = \"NAME\"` under `[server.capture]` in \
                                      the kb.toml of the daemon and restart it";

/// What the daemon says about the corpus of the desk (`GET /api/identity`).
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct DeskHome {
    /// Its corpora.
    #[serde(default)]
    pub kbs: Vec<serde_json::Value>,
    /// Absent on a daemon from before the key.
    #[serde(default)]
    desk: Option<DeskKey>,
    #[serde(default)]
    terminal: serde_json::Value,
}

#[derive(Debug, serde::Deserialize)]
struct DeskKey {
    kb: Option<String>,
}

impl DeskHome {
    /// The corpus the key names, `None` when it is not set. An error when it
    /// names one that is not there.
    pub(crate) fn chosen(&self) -> Result<Option<&str>> {
        let Some(name) = self.desk.as_ref().and_then(|d| d.kb.as_deref()) else {
            return Ok(None);
        };
        if !self.kbs.iter().any(|k| k.as_str() == Some(name)) {
            anyhow::bail!(
                "`[server.capture] desk_kb` names `{name}`, which this daemon does not have ({}): \
                 correct it in the kb.toml of the daemon, or pass --kb",
                kb_name_list(self.kbs.iter())
            );
        }
        Ok(Some(name))
    }

    /// The upload corpus of the terminals: their Files tab lists no draft
    /// from it.
    pub(crate) fn files_corpus(&self) -> Option<&str> {
        self.terminal["files"]["kb"].as_str()
    }

    /// Whether the daemon knows the key at all.
    pub(crate) fn knows_the_key(&self) -> bool {
        self.desk.is_some()
    }
}

pub(crate) async fn desk_home(daemon: Option<&str>, bearer: Option<&str>) -> Result<DeskHome> {
    let base = daemon.unwrap_or(DEFAULT_DAEMON).trim_end_matches('/');
    let url = format!("{base}/api/identity");
    let client = client_with_timeout_and_bearer(5, bearer)?;
    let resp = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    resp.error_for_status()?
        .json()
        .await
        .with_context(|| format!("parse JSON from {url}"))
}

/// The corpus of `kb desk offer`, `ls`, `update` and `wait`: `--kb`, else what
/// `[server.capture] desk_kb` names, else the only one there is. With several
/// and no key it is an error that says how to set the key: a draft never goes
/// to a corpus that nobody named.
pub(crate) async fn resolve_desk_kb(
    explicit: Option<&str>,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<String> {
    if let Some(k) = explicit {
        return Ok(k.to_string());
    }
    let home = desk_home(daemon, bearer).await?;
    if let Some(name) = home.chosen()? {
        return Ok(name.to_string());
    }
    match home.kbs.as_slice() {
        [] => anyhow::bail!("no kbs configured"),
        [only] => Ok(only
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("kb without a name"))?
            .to_string()),
        several => {
            let how = if home.knows_the_key() {
                format!("To choose one for good, {SET_DESK_KB}")
            } else {
                "This daemon is too old for a desk corpus of its own".to_string()
            };
            anyhow::bail!(
                "{} kbs configured ({}) and none is the desk: pass --kb to pick one. {how}",
                several.len(),
                kb_name_list(several.iter())
            )
        }
    }
}

/// Names of corpora for a message: at most [`KB_NAMES_SHOWN`], then how many
/// more there are.
fn kb_name_list<'a>(names: impl ExactSizeIterator<Item = &'a serde_json::Value>) -> String {
    let total = names.len();
    let shown: Vec<&str> = names
        .take(KB_NAMES_SHOWN)
        .filter_map(|k| k.as_str())
        .collect();
    let mut list = shown.join(", ");
    if total > KB_NAMES_SHOWN {
        list.push_str(&format!(" and {} more", total - KB_NAMES_SHOWN));
    }
    list
}

const KB_NAMES_SHOWN: usize = 20;

/// GC-B5 — record an agent-driven read (`kb cat`/`kb get`/`kb read`) into the same
/// `history` "open" row the SPA writes on artifact view (`POST
/// /api/kb/{kb}/history/open`), tagged `source: "cli"` so it's
/// distinguishable from a human scroll session (invariant #19: touched !=
/// read — a CLI dump is neither; it's an explicit pull, recorded via the
/// existing open-visit mechanism per the roadmap ask). `base` is an
/// already-detected reachable daemon URL (from `detect_daemon`), not
/// re-resolved here.
pub async fn record_open_cli(base: &str, kb: &str, id: &str, bearer: Option<&str>) -> Result<()> {
    let url = format!(
        "{}/api/kb/{}/history/open",
        base.trim_end_matches('/'),
        encode_path_segment(kb),
    );
    let client = client_with_timeout_and_bearer(5, bearer)?;
    let resp = client
        .post(&url)
        .json(&serde_json::json!({ "artifact_id": id, "source": "cli" }))
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("POST {url}: HTTP {status} — {body}");
    }
    Ok(())
}

/// True if `kb` contains a doc with this exact id. Probes
/// `GET /api/kb/{kb}/docs/{id}`: 200 → true, 404 → false, other → Err.
/// Doc-space fallback for the comments verbs' kb auto-resolve, used when
/// an id has no review file yet (e.g. `kb comments add`, or an id copied
/// from `kb search`). Comment-bearing ids resolve in review-space first.
pub async fn kb_has_doc(
    daemon: Option<&str>,
    kb: &str,
    id: &str,
    bearer: Option<&str>,
) -> Result<bool> {
    let base = daemon.unwrap_or(DEFAULT_DAEMON).trim_end_matches('/');
    let url = format!(
        "{base}/api/kb/{}/docs/{}",
        encode_path_segment(kb),
        encode_path_segment(id),
    );
    let client = client_with_timeout_and_bearer(5, bearer)?;
    let resp = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    match resp.status().as_u16() {
        200 => Ok(true),
        404 => Ok(false),
        s => anyhow::bail!("GET {url}: HTTP {s}"),
    }
}

/// The flags that make a printed follow-up command reach the same corpus:
/// ` --kb <name>`, and ` --daemon <url>` unless it is the default one. A
/// command without `--kb` fails as soon as a second kb is configured.
pub(crate) fn target_flags(kb: &str, daemon: Option<&str>) -> String {
    use crate::commands::sessions_handoff::sh_quote;
    let mut flags = format!(" --kb {}", sh_quote(kb));
    if let Some(url) = daemon.map(|d| d.trim_end_matches('/')) {
        if url != DEFAULT_DAEMON {
            flags.push_str(&format!(" --daemon {}", sh_quote(url)));
        }
    }
    flags
}

/// Percent-encode a URL path segment. CLI verbs build URLs by
/// interpolating user-supplied `kb` / `artifact_id` / `src` into
/// `format!("{base}/api/kb/{kb}/...")`. A kb name or id containing `/`,
/// `#`, `?`, or non-ASCII characters used to produce a malformed URL —
/// deep-review K8. This helper escapes the standard "non-segment"
/// charset (RFC 3986 unreserved + sub-delims minus the path delimiters).
pub fn encode_path_segment(seg: &str) -> String {
    // percent-encode anything outside the unreserved set + a small
    // safe subset of sub-delims that segments accept (`-._~`). Stays
    // conservative: anything ambiguous gets encoded.
    let mut out = String::with_capacity(seg.len());
    for b in seg.as_bytes() {
        let c = *b;
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~') {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// Resolve `(kb?, target)` to `(kb_name, artifact_id)` via the daemon's
/// `/lookup`. `target` is either a 12-hex id or a source-relative
/// path / unique filename. Single-positional shape shared by the verbs
/// that take exactly one artifact (`kb list add`, formerly
/// `kb bookmark`); `commands::comments` keeps its id+--path pair.
pub async fn resolve_artifact_target(
    kb: Option<&str>,
    target: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<(String, String)> {
    let resolved_kb = resolve_default_kb(kb, daemon, bearer).await?;
    let id = resolve_artifact_id(&resolved_kb, target, daemon, bearer).await?;
    Ok((resolved_kb, id))
}

/// What a request that got NO HTTP status at all tells us.
/// Prevents: a write that timed out client-side after the daemon accepted it
/// (slow daemon on an IO-bound host) printing only the bare request line, so an
/// agent retries and duplicates the post/reply. No such duplicate is recorded
/// yet; this is the wording half of the AH8 review finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransportKind {
    Connect,
    Timeout,
    Other,
}

/// Connect is checked FIRST: an OS-level connect timeout sets both flags, and a
/// failed connect proves the request was never written.
pub(crate) fn transport_kind(e: &reqwest::Error) -> TransportKind {
    if e.is_connect() {
        TransportKind::Connect
    } else if e.is_timeout() {
        TransportKind::Timeout
    } else {
        TransportKind::Other
    }
}

/// One-line wording for a no-status failure (the omp adapter shows only the
/// first stderr line). `read_first` names the read to run before re-sending a
/// write; `None` falls back to a generic pointer.
pub(crate) fn transport_note(
    what: &str,
    kind: TransportKind,
    mutating: bool,
    origin: &str,
    read_first: Option<&str>,
) -> String {
    let next = match read_first {
        Some(r) => format!("run {r} before sending it again"),
        None => {
            "check the current state with this verb's own list/show read before sending it again"
                .to_string()
        }
    };
    match (kind, mutating) {
        (TransportKind::Connect, _) => format!(
            "{what}: nothing was sent — daemon not reachable at {origin}; start it with `kb daemon`"
        ),
        (TransportKind::Timeout, false) => format!(
            "{what}: no answer before the client timeout — the daemon may be busy rather than down; this was a read, so retrying is safe"
        ),
        (TransportKind::Timeout, true) => format!(
            "{what}: no answer before the client timeout — the write may have landed (the daemon may still be finishing it); {next}"
        ),
        (TransportKind::Other, true) => format!(
            "{what}: the connection failed after the request may have been sent — the write may have landed; {next}"
        ),
        (TransportKind::Other, false) => what.to_string(),
    }
}

/// Send a request; on a no-status failure attach `transport_note` as context
/// while keeping the `reqwest::Error` as the source. Deliberately NOT wrapped
/// in `outbox::Transient`: only `kb remember` may spool.
pub(crate) async fn send_noting_transport(
    req: reqwest::RequestBuilder,
    what: &str,
    read_first: Option<&str>,
) -> Result<reqwest::Response> {
    let (client, built) = req.build_split();
    let request = built.with_context(|| what.to_string())?;
    let m = request.method().clone();
    let mutating = !(m == reqwest::Method::GET || m == reqwest::Method::HEAD);
    let origin = request.url().origin().ascii_serialization();
    match client.execute(request).await {
        Ok(resp) => Ok(resp),
        Err(e) => {
            let note = transport_note(what, transport_kind(&e), mutating, &origin, read_first);
            Err(anyhow::Error::new(e).context(note))
        }
    }
}

/// Send a built request, mapping non-2xx to a problem+json-aware error
/// (`detail` surfaced when present). Returns the parsed JSON body
/// (`Null` for empty 204-style responses).
pub async fn send_json(req: reqwest::RequestBuilder, what: &str) -> Result<serde_json::Value> {
    let resp = send_noting_transport(req, what, None).await?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(Refused::new(&format!("{what} failed: HTTP {status}"), text).into());
    }
    Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
}

/// The daemon answered, but not with a success. A caller that treats one kind
/// of refusal as an outcome finds it with `downcast_ref`.
#[derive(Debug)]
pub struct Refused {
    what: String,
    /// The `type` of its problem+json.
    pub problem: Option<String>,
    /// Its sentence, or the whole answer when it is no problem+json.
    pub detail: String,
}

impl Refused {
    pub fn new(what: &str, body: String) -> Self {
        let problem = serde_json::from_str::<serde_json::Value>(&body).ok();
        let field = |key: &str| Some(problem.as_ref()?.get(key)?.as_str()?.to_string());
        Self {
            what: what.to_string(),
            problem: field("type"),
            detail: field("detail").unwrap_or(body),
        }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} — {}", self.what, self.detail)
    }
}

impl std::error::Error for Refused {}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn target_flags_name_the_kb_and_a_daemon_that_is_not_the_default() {
        use super::target_flags;
        assert_eq!(target_flags("canon", None), " --kb canon");
        let default = Some("http://127.0.0.1:4000/");
        assert_eq!(target_flags("canon", default), " --kb canon");
        assert_eq!(
            target_flags("canon", Some("http://box:4100/")),
            " --kb canon --daemon http://box:4100"
        );
    }

    /// A client with a timeout names it in its `Debug` text, one without does
    /// not; the first assertion holds that true.
    #[test]
    fn the_events_client_has_no_request_timeout() {
        let text = |c: reqwest::Client| format!("{c:?}").to_lowercase();
        let ordinary = super::client_with_exact_timeout(super::Duration::from_secs(5), None);
        assert!(text(ordinary.unwrap()).contains("timeout"));
        let events = text(super::client_for_events(None).unwrap());
        assert!(!events.contains("timeout"), "{events}");
        assert!(events.contains("kb-cli"), "{events}");
    }

    #[tokio::test]
    async fn daemon_client_does_not_follow_redirects_on_loopback() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut b = [0u8; 1024];
            let _ = s.read(&mut b).await;
            let _ = s
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/x\r\nContent-Length: 0\r\n\r\n")
                .await;
        });
        let url = format!("http://127.0.0.1:{port}");
        let c = super::client_for_daemon(5, None, &url).unwrap();
        let r = c.get(format!("{url}/a")).send().await.unwrap();
        assert_eq!(r.status().as_u16(), 302, "redirect must not be followed");
    }

    /// Test-only daemon stub: answers EVERY request with `body` and records
    /// each request line, so a test can assert what a verb asked for.
    pub(crate) fn recording_stub(
        body: &'static str,
    ) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { continue };
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                let _ = tx.send(line.trim().to_string());
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        (format!("http://{addr}"), rx)
    }

    /// Every name-only `GET /api/kbs` caller asks for the config-only
    /// listing (`counts=false`), never the per-corpus row-count fan-out.
    #[tokio::test]
    async fn resolve_default_kb_asks_for_the_config_only_listing() {
        let (url, rx) = recording_stub(r#"[{"name":"only"}]"#);
        let kb = resolve_default_kb(None, Some(&url), None).await.unwrap();
        assert_eq!(kb, "only");
        let line = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert_eq!(line, "GET /api/kbs?counts=false HTTP/1.1");
    }
    use super::*;

    async fn refusal_for(names: &[String]) -> String {
        let rows: Vec<serde_json::Value> = names
            .iter()
            .map(|n| serde_json::json!({ "name": n }))
            .collect();
        let body = serde_json::Value::Array(rows).to_string().into_boxed_str();
        let body: &'static str = Box::leak(body);
        let (url, _rx) = recording_stub(body);
        resolve_default_kb(None, Some(&url), None)
            .await
            .unwrap_err()
            .to_string()
    }

    #[tokio::test]
    async fn several_kbs_are_named_in_the_refusal() {
        let names: Vec<String> = ["alpha", "beta", "gamma"].map(String::from).to_vec();
        assert_eq!(
            refusal_for(&names).await,
            "3 kbs configured (alpha, beta, gamma): pass --kb to pick one"
        );
        let many: Vec<String> = (0..25).map(|i| format!("k{i:02}")).collect();
        assert_eq!(
            refusal_for(&many).await,
            format!(
                "25 kbs configured ({} and 5 more): pass --kb to pick one",
                many[..20].join(", ")
            )
        );
    }

    async fn desk_on(identity: &'static str) -> std::result::Result<String, String> {
        let (url, _rx) = recording_stub(identity);
        resolve_desk_kb(None, Some(&url), None)
            .await
            .map_err(|e| e.to_string())
    }

    #[tokio::test]
    async fn the_desk_goes_where_the_key_says() {
        let set = r#"{"kbs":["alpha","beta"],"desk":{"kb":"beta","served_by":[]}}"#;
        assert_eq!(desk_on(set).await.unwrap(), "beta");
        // `--kb` wins, and then nobody is asked.
        let kb = resolve_desk_kb(Some("alpha"), Some("http://127.0.0.1:9"), None).await;
        assert_eq!(kb.unwrap(), "alpha");
        // One corpus needs no key.
        let one = r#"{"kbs":["only"],"desk":{"kb":null,"served_by":[]}}"#;
        assert_eq!(desk_on(one).await.unwrap(), "only");
    }

    #[tokio::test]
    async fn without_the_key_the_refusal_names_it() {
        let unset = r#"{"kbs":["alpha","beta"],"desk":{"kb":null,"served_by":[]}}"#;
        let why = desk_on(unset).await.unwrap_err();
        assert_eq!(
            why,
            "2 kbs configured (alpha, beta) and none is the desk: pass --kb to pick one. To \
             choose one for good, write `desk_kb = \"NAME\"` under `[server.capture]` in the \
             kb.toml of the daemon and restart it"
        );
        // An older daemon would ignore the key: do not send anyone to write it.
        let old = desk_on(r#"{"kbs":["alpha","beta"]}"#).await.unwrap_err();
        assert!(
            old.contains("pass --kb") && old.contains("too old"),
            "{old}"
        );
        assert!(!old.contains("desk_kb"), "{old}");
        let gone = r#"{"kbs":["alpha"],"desk":{"kb":"nope","served_by":[]}}"#;
        let why = desk_on(gone).await.unwrap_err();
        assert!(
            why.contains("names `nope`") && why.contains("(alpha)"),
            "{why}"
        );
    }

    #[test]
    fn encode_path_segment_passes_unreserved() {
        assert_eq!(encode_path_segment("abc123-_.~"), "abc123-_.~");
    }

    #[test]
    fn encode_path_segment_escapes_slash_hash_question() {
        assert_eq!(encode_path_segment("a/b"), "a%2Fb");
        assert_eq!(encode_path_segment("a#b"), "a%23b");
        assert_eq!(encode_path_segment("a?b"), "a%3Fb");
        assert_eq!(encode_path_segment("a b"), "a%20b");
    }

    #[test]
    fn encode_path_segment_handles_utf8() {
        // 漢 = 0xE6 0xBC 0xA2 → each byte percent-encoded.
        assert_eq!(encode_path_segment("漢"), "%E6%BC%A2");
    }

    #[test]
    fn client_builder_accepts_bearer() {
        let c = client_with_timeout_and_bearer(5, Some("secret"));
        assert!(c.is_ok());
    }

    #[test]
    fn client_builder_rejects_bearer_with_control_bytes() {
        let c = client_with_timeout_and_bearer(5, Some("bad\ntoken"));
        assert!(c.is_err());
    }

    /// One-shot stub that accepts a connection and never answers.
    pub(crate) fn silent_stub() -> String {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let Ok((mut s, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            std::thread::sleep(std::time::Duration::from_secs(8));
        });
        format!("http://{addr}")
    }

    /// An origin nothing listens on (the listener is dropped).
    pub(crate) fn dead_origin() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn a_slow_daemon_is_told_from_none() {
        let wait = std::time::Duration::from_secs(1);
        let slow = silent_stub();
        let said = find_daemon_within(Some(&slow), None, wait).await;
        assert_eq!(
            said.unwrap_err(),
            format!(
                "kb at {slow} did not answer in 1 seconds; it may just have started, \
                 so try again in a moment"
            )
        );
        let gone = dead_origin();
        let said = find_daemon_within(Some(&gone), None, wait).await;
        assert_eq!(said.unwrap_err(), format!("daemon at {gone} not reachable"));
    }

    #[test]
    fn the_flag_then_the_environment_then_the_default() {
        let at = |flag, env| {
            let address = choose_address(flag, env, None, Some("tok"));
            assert!(!address.withheld);
            assert_eq!(address.bearer.as_deref(), Some("tok"));
            address.daemon
        };
        let other = "http://127.0.0.1:4010";
        assert_eq!(at(None, None), None);
        assert_eq!(at(None, Some(" ")), None);
        // The default one by name is the default one: the disk is still read
        // when it does not run.
        assert_eq!(at(None, Some("http://127.0.0.1:4000/")), None);
        assert_eq!(at(None, Some("http://127.0.0.1:4010/")).unwrap(), other);
        assert_eq!(at(Some(other), Some("http://127.0.0.1:9")).unwrap(), other);
        assert_eq!(
            at(Some("https://kb.example"), None).unwrap(),
            "https://kb.example"
        );
    }

    #[test]
    fn an_address_of_the_environment_gets_the_token_only_when_it_is_known() {
        let far = "https://kb.example";
        let known = choose_address(None, Some(far), Some("https://kb.example/\n"), Some("tok"));
        assert_eq!(known.bearer.as_deref(), Some("tok"));
        for stored in [
            None,
            Some(""),
            Some("https://kb.example.org\nhttps://kb.example"),
        ] {
            let unknown = choose_address(None, Some(far), stored, Some("tok"));
            assert_eq!(unknown.daemon.as_deref(), Some(far));
            assert_eq!(
                (unknown.bearer, unknown.withheld),
                (None, true),
                "{stored:?}"
            );
        }
        let disguised = choose_address(None, Some("http://127.0.0.1@kb.example"), None, Some("t"));
        assert!(disguised.withheld);
        // Without a token there is nothing to keep back.
        assert!(!choose_address(None, Some(far), None, None).withheld);
    }

    fn short_client() -> reqwest::Client {
        client_with_exact_timeout(std::time::Duration::from_millis(300), None).unwrap()
    }

    #[test]
    fn transport_note_wording_is_pinned() {
        let o = "http://127.0.0.1:9";
        let rf = Some("`kb slate delta`");
        let all = [
            TransportKind::Connect,
            TransportKind::Timeout,
            TransportKind::Other,
        ];
        assert_eq!(
            transport_note("POST x", TransportKind::Connect, true, o, rf),
            "POST x: nothing was sent — daemon not reachable at http://127.0.0.1:9; start it with `kb daemon`"
        );
        assert_eq!(
            transport_note("POST x", TransportKind::Connect, false, o, rf),
            "POST x: nothing was sent — daemon not reachable at http://127.0.0.1:9; start it with `kb daemon`"
        );
        assert_eq!(
            transport_note("POST x", TransportKind::Timeout, false, o, rf),
            "POST x: no answer before the client timeout — the daemon may be busy rather than down; this was a read, so retrying is safe"
        );
        assert_eq!(
            transport_note("POST x", TransportKind::Timeout, true, o, rf),
            "POST x: no answer before the client timeout — the write may have landed (the daemon may still be finishing it); run `kb slate delta` before sending it again"
        );
        assert_eq!(
            transport_note("POST x", TransportKind::Timeout, true, o, None),
            "POST x: no answer before the client timeout — the write may have landed (the daemon may still be finishing it); check the current state with this verb's own list/show read before sending it again"
        );
        assert_eq!(
            transport_note("POST x", TransportKind::Other, true, o, rf),
            "POST x: the connection failed after the request may have been sent — the write may have landed; run `kb slate delta` before sending it again"
        );
        assert_eq!(
            transport_note("POST x", TransportKind::Other, true, o, None),
            "POST x: the connection failed after the request may have been sent — the write may have landed; check the current state with this verb's own list/show read before sending it again"
        );
        assert_eq!(
            transport_note("POST x", TransportKind::Other, false, o, rf),
            "POST x"
        );
        for k in all {
            for m in [true, false] {
                for r in [rf, None] {
                    let n = transport_note("POST x", k, m, o, r);
                    assert!(!n.contains('\n'), "{n}");
                    let landed = n.contains("may have landed");
                    assert_eq!(landed, m && k != TransportKind::Connect, "{n}");
                    if k == TransportKind::Connect {
                        assert!(n.contains("nothing was sent") && n.contains(o));
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn send_json_timeout_on_post_says_write_may_have_landed() {
        let c = short_client();
        let err = send_json(
            c.post(format!("{}/x", silent_stub()))
                .json(&serde_json::json!({})),
            "add thing",
        )
        .await
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            transport_note("add thing", TransportKind::Timeout, true, "", None)
        );
    }

    #[tokio::test]
    async fn send_json_timeout_on_get_says_retry_is_safe() {
        let c = short_client();
        let err = send_json(c.get(format!("{}/x", silent_stub())), "read thing")
            .await
            .unwrap_err();
        let s = err.to_string();
        assert!(s.contains("this was a read, so retrying is safe"), "{s}");
        assert!(!s.contains("may have landed"), "{s}");
    }

    #[tokio::test]
    async fn send_json_connect_refused_says_nothing_was_sent() {
        let c = short_client();
        let dead = dead_origin();
        let err = send_json(
            c.post(format!("{dead}/x")).json(&serde_json::json!({})),
            "add thing",
        )
        .await
        .unwrap_err();
        let s = err.to_string();
        assert!(s.contains("nothing was sent"), "{s}");
        assert!(s.contains(&dead), "{s}");
        assert!(!s.contains("may have landed"), "{s}");
    }

    #[tokio::test]
    async fn transport_error_keeps_the_reqwest_cause_and_is_not_transient() {
        let c = short_client();
        let err = send_json(
            c.post(format!("{}/x", silent_stub()))
                .json(&serde_json::json!({})),
            "add thing",
        )
        .await
        .unwrap_err();
        assert!(err.downcast_ref::<reqwest::Error>().is_some());
        assert!(format!("{err:#}").contains("error sending request"));
        assert!(!crate::outbox::is_transient(&err));
    }
}
