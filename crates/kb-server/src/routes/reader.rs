//! The reader surface: a second, read-only trust boundary.
//!
//! `[reader]` (off by default) gives ONE dedicated Host a hand-rendered,
//! sanitised view of an explicit allowlist of corpora, reached by an
//! unguessable link token in the URL path (`/r/<token>/...`). It exists for
//! browsers that cannot run the SPA (an e-ink reader) and for sharing a link
//! without handing out the operator bearer.
//!
//! WHY IT IS NOT AN `/api` ROUTE. The `/api` tree is one trust tier
//! (invariant #4): admission means full co-operator. A link token is a
//! bearer CAPABILITY over named corpora and nothing else, so it lives
//! outside that tree entirely: it never calls `auth_bearer`,
//! `is_loopback_origin` or `resolve_identity`, grants no identity, and no
//! header (`Remote-User`, `Authorization`, `X-Kb-Token`) is ever read. The
//! reader Host is refused on `/api`, `/capture` and `/metrics` by
//! `host_guard`, and answered by [`try_serve`] from the top-level fallback
//! before the SPA shell can be.
//!
//! THE GATE ([`serve`]), in order: Host equals `[reader] hostname`
//! (otherwise [`try_serve`] returns `None` and today's fallback runs
//! untouched); GET/HEAD only; the path shape; the token's shape; SHA-256 of
//! the presented token compared in constant time against EVERY stored hash
//! (no early exit); not revoked and not expired (a well-shaped token that
//! fails here is the ONLY thing the per-client failure budget counts, and a
//! token that validates is never refused by it); the per-token budget; then
//! the grant: token kbs ∩ `[reader] corpora`
//! (already purged of personal corpora by `KbConfig::reader_refusal`), each
//! re-checked against the live kb.
//!
//! EVERY refusal is one byte-identical empty 404 ([`not_found`]): bad,
//! expired or revoked token, wrong method, unknown path, a kb outside the
//! grant, a missing document, a token whose grant is empty. The only other
//! statuses are 429 on a budget and a bare 500 when a corpus listing fails.
//!
//! LOGS. The token never appears in a log line: the request span records the
//! path through [`redact_path`] (`/r/_/...`), and the one INFO audit line per
//! authorised request carries the token ID, never the token. A plain-http hit
//! on the reader Host reaches the reverse proxy BEFORE this daemon sees it;
//! that proxy's own access log (and the cleartext hop) is outside this
//! module's control, so the link must be opened over https only.

use crate::middleware::{
    effective_host_name_of, normalize_host_label, peer_is_trusted, split_host_port, timing_safe_eq,
    xff_real_client,
};
use crate::routes::reader_render::{self as view, Links};
use crate::state::{KbContext, KbHandles};
use axum::{
    body::Body,
    http::{header, HeaderMap, HeaderValue, Method, Response, StatusCode, Uri},
};
use kb_core::config::{KbConfig, ReaderSection};
use kb_core::reader_html::{self, RenderCtx};
use kb_core::reader_tokens::{self, TokenRecord, TokenStore};
use kb_core::storage::lance::DocSummary;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Most documents shown on the home page's "Recent" list.
const HOME_RECENT: usize = 20;
/// Search hits shown.
const SEARCH_HITS: usize = 20;
/// Longest search query, in characters.
const MAX_QUERY_CHARS: usize = 200;
/// Highest page number honoured.
const MAX_PAGE: usize = 10_000;
/// Entries kept in the rendered-body memo before it is dropped wholesale.
const RENDER_CACHE_MAX: usize = 64;

/// The Content-Security-Policy on every reader response. `sandbox` is
/// deliberately absent: on an old WebKit it can turn the search form's
/// `form-action 'self'` into a blocked submit (opaque origin), and the
/// server-side sanitiser, not the header, is the control.
pub const READER_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; \
form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// A fixed-window counter map keyed by a string. Memory is bounded: expired
/// windows are swept amortised, and a map that is still huge after a sweep
/// (an address-rotating flood) is dropped wholesale rather than grown.
struct KeyedLimiter {
    cap: u32,
    window: Duration,
    map: Mutex<HashMap<String, (Instant, u32)>>,
}

impl KeyedLimiter {
    const SWEEP_AT: usize = 4096;
    const HARD_MAX: usize = 16_384;

    fn new(cap: u32, window: Duration) -> Self {
        Self {
            cap,
            window,
            map: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Instant, u32)>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hits recorded for `key` in the current window.
    fn hits(&self, key: &str) -> u32 {
        let m = self.lock();
        match m.get(key) {
            Some((start, n)) if start.elapsed() < self.window => *n,
            _ => 0,
        }
    }

    /// Seconds until `key`'s window ends (at least 1).
    fn retry_after(&self, key: &str) -> u64 {
        let m = self.lock();
        m.get(key)
            .map(|(start, _)| self.window.saturating_sub(start.elapsed()).as_secs().max(1))
            .unwrap_or(1)
    }

    /// Record one hit and return the count including it.
    fn hit(&self, key: &str) -> u32 {
        let mut m = self.lock();
        if m.len() >= Self::SWEEP_AT {
            let w = self.window;
            m.retain(|_, (start, _)| start.elapsed() < w);
            if m.len() >= Self::HARD_MAX {
                m.clear();
            }
        }
        let now = Instant::now();
        let e = m.entry(key.to_string()).or_insert((now, 0));
        if e.0.elapsed() >= self.window {
            *e = (now, 0);
        }
        e.1 = e.1.saturating_add(1);
        e.1
    }

    /// `Ok` and one slot taken, or `Err(retry_after_secs)` when the window
    /// is already full.
    fn consume(&self, key: &str) -> Result<(), u64> {
        if self.hits(key) >= self.cap {
            return Err(self.retry_after(key));
        }
        self.hit(key);
        Ok(())
    }
}

type CacheKey = (String, String, u64, i64, u64, String);

/// Everything the reader needs at request time. Built once per boot by
/// [`KbHandles::with_config`](crate::state::KbHandles::with_config).
pub struct ReaderRuntime {
    /// Normalised `[reader] hostname`.
    pub hostname: String,
    pub cfg: ReaderSection,
    /// `[reader] corpora` minus every corpus `KbConfig::reader_refusal`
    /// names: the CEILING a token's own list is intersected with.
    pub allowed: BTreeSet<String>,
    pub store: Arc<TokenStore>,
    token_limiter: KeyedLimiter,
    fail_limiter: KeyedLimiter,
    render_cache: Mutex<HashMap<CacheKey, Arc<String>>>,
    /// Daemon state directory: where last-use is persisted (never the token
    /// directory, which the daemon does not write).
    state_dir: PathBuf,
    last_used: Mutex<LastUsed>,
}

/// Last-use bookkeeping: the in-memory map, and when it was last flushed.
struct LastUsed {
    map: std::collections::BTreeMap<String, i64>,
    flushed_at: Option<Instant>,
}

/// Last-use is flushed to disk at most this often.
const LAST_USED_FLUSH: Duration = Duration::from_secs(60);

impl ReaderRuntime {
    /// Note that token `id` was used `now`, and persist the map at most once
    /// per [`LAST_USED_FLUSH`]. Returns the map to write when a flush is due.
    fn touch(&self, id: &str, now: i64) -> Option<std::collections::BTreeMap<String, i64>> {
        let mut lu = self.last_used.lock().unwrap_or_else(|e| e.into_inner());
        lu.map.insert(id.to_string(), now);
        let due = lu.flushed_at.is_none_or(|t| t.elapsed() >= LAST_USED_FLUSH);
        if due {
            lu.flushed_at = Some(Instant::now());
            Some(lu.map.clone())
        } else {
            None
        }
    }
}

impl ReaderRuntime {
    /// `None` when the reader is off, or on but unusable (no parseable
    /// hostname): an unusable section fails CLOSED to "nothing mounted".
    pub fn from_config(cfg: &KbConfig, state_dir: &Path) -> Option<Self> {
        let r = &cfg.reader;
        if !r.enabled {
            return None;
        }
        // Config validation is advisory on a first boot (only a reload gates
        // on it), so the daemon re-checks here: ANY hard `[reader]` problem
        // other than a single refused corpus (which is just dropped from the
        // ceiling below) leaves the reader unmounted.
        let fatal: Vec<String> = cfg
            .validate()
            .into_iter()
            .filter(|i| i.is_hard())
            .filter(|i| {
                i.pointer.starts_with("/reader") && !i.pointer.starts_with("/reader/corpora/")
            })
            .map(|i| format!("{}: {}", i.pointer, i.message))
            .collect();
        if !fatal.is_empty() {
            tracing::warn!(problems = ?fatal, "[reader] is enabled but its configuration is invalid: the reader is NOT mounted");
            return None;
        }
        let Some(hostname) = normalize_host_label(&r.hostname) else {
            tracing::warn!(
                "[reader] is enabled but `hostname` is unusable: the reader is NOT mounted"
            );
            return None;
        };
        let mut allowed = BTreeSet::new();
        for name in &r.corpora {
            match cfg.reader_refusal(name) {
                None => {
                    allowed.insert(name.clone());
                }
                Some(why) => {
                    tracing::warn!(kb = %name, "[reader] corpus is NOT exposed: {why}");
                }
            }
        }
        let dir = if r.tokens_dir.trim().is_empty() {
            state_dir.join("reader-tokens")
        } else {
            PathBuf::from(r.tokens_dir.trim())
        };
        Some(Self {
            hostname,
            cfg: r.clone(),
            allowed,
            store: Arc::new(TokenStore::new(dir)),
            token_limiter: KeyedLimiter::new(r.rate_per_minute, Duration::from_secs(60)),
            fail_limiter: KeyedLimiter::new(r.fail_per_minute, Duration::from_secs(60)),
            render_cache: Mutex::new(HashMap::new()),
            state_dir: state_dir.to_path_buf(),
            last_used: Mutex::new(LastUsed {
                map: reader_tokens::read_last_used(state_dir),
                flushed_at: None,
            }),
        })
    }
}

/// The request path with the token segment replaced, for log fields:
/// `/r/<token>/k/x` becomes `/r/_/k/x`. Applied to EVERY request span, on
/// every Host, because a mistyped host that lands elsewhere still carried
/// the token in its path.
pub fn redact_path(path: &str) -> Cow<'_, str> {
    match path.strip_prefix("/r/") {
        Some(rest) => match rest.find('/') {
            Some(i) => Cow::Owned(format!("/r/_{}", &rest[i..])),
            None => Cow::Borrowed("/r/_"),
        },
        None => Cow::Borrowed(path),
    }
}

/// The client address used for budgets: the TCP peer, or the real client
/// from `X-Forwarded-For` when (and only when) the peer is a trusted hop.
/// Loopback gets no bypass: a loopback peer is simply a client.
fn client_ip(peer: Option<IpAddr>, headers: &HeaderMap, trusted: &[IpAddr]) -> Option<IpAddr> {
    let peer = peer?;
    if peer_is_trusted(Some(peer), trusted) {
        if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(real) = xff_real_client(xff, trusted) {
                return Some(real);
            }
        }
    }
    Some(peer)
}

/// Budget key: an IPv6 address collapses to its /64 so rotating within a
/// delegated prefix does not mint fresh budgets.
fn limiter_key(ip: Option<IpAddr>) -> String {
    // An IPv4 peer on a dual-stack socket arrives as `::ffff:a.b.c.d`; without
    // this every such client would share one /64 bucket.
    match ip.map(|i| i.to_canonical()) {
        None => "unknown".to_string(),
        Some(IpAddr::V4(v4)) => v4.to_string(),
        Some(IpAddr::V6(v6)) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

fn apply_headers(resp: &mut Response<Body>) {
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(READER_CSP),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    h.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
}

/// THE one refusal: an empty 404 with the fixed header set. Every denial
/// path returns exactly this, so nothing distinguishes a wrong token from an
/// expired one, a forbidden corpus from a missing one, or an unknown path.
pub fn not_found() -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::NOT_FOUND;
    apply_headers(&mut resp);
    resp
}

fn too_many(retry_after: u64) -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::TOO_MANY_REQUESTS;
    apply_headers(&mut resp);
    if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
        resp.headers_mut().insert(header::RETRY_AFTER, v);
    }
    resp
}

fn server_error() -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
    apply_headers(&mut resp);
    resp
}

fn page(body: String) -> Response<Body> {
    let mut resp = Response::new(Body::from(body));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    apply_headers(&mut resp);
    resp
}

/// What a request under `/r/<token>` asks for.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    Home,
    Kb(String),
    Search(String),
    Doc(String, String),
}

fn kb_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn doc_id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Parse what follows the token: `""`/`/`, `/k/{kb}[/]`, `/k/{kb}/search[/]`,
/// `/k/{kb}/d/{id}[/]`. Anything else (empty middle segments, dots, extra
/// segments, bad characters) is `None`.
fn parse_tail(tail: &str) -> Option<Route> {
    // What follows the token segment is empty or starts with `/`.
    if !tail.is_empty() && !tail.starts_with('/') {
        return None;
    }
    let t = tail.strip_prefix('/').unwrap_or(tail);
    let t = t.strip_suffix('/').unwrap_or(t);
    if t.is_empty() {
        return if tail.is_empty() || tail == "/" {
            Some(Route::Home)
        } else {
            None
        };
    }
    let segs: Vec<&str> = t.split('/').collect();
    match segs.as_slice() {
        ["k", kb] if kb_name_ok(kb) => Some(Route::Kb((*kb).to_string())),
        ["k", kb, "search"] if kb_name_ok(kb) => Some(Route::Search((*kb).to_string())),
        ["k", kb, "d", id] if kb_name_ok(kb) && doc_id_ok(id) => {
            Some(Route::Doc((*kb).to_string(), (*id).to_string()))
        }
        _ => None,
    }
}

/// Hand the request to the reader when it is for the reader Host; `None`
/// means "not mine, carry on exactly as before" (the reader is off, or the
/// Host is anything else).
pub async fn try_serve(
    state: &Arc<KbHandles>,
    peer: Option<IpAddr>,
    method: &Method,
    headers: &HeaderMap,
    uri: &Uri,
) -> Option<Response<Body>> {
    let rt = state.reader.as_ref()?;
    if !is_reader_host(rt, headers, uri) {
        return None;
    }
    Some(serve(state, rt, peer, method, headers, uri).await)
}

fn is_reader_host(rt: &ReaderRuntime, headers: &HeaderMap, uri: &Uri) -> bool {
    effective_host_name_of(headers, uri)
        .and_then(split_host_port)
        .is_some_and(|(label, _port)| label == rt.hostname)
}

/// Is this request addressed to the reader Host? Used by the one route that
/// is registered before the fallback (`/healthz`), so the reader Host gets
/// its uniform 404 there too instead of the daemon's name and kb count.
pub fn addressed_to_reader(state: &KbHandles, headers: &HeaderMap, uri: &Uri) -> bool {
    state
        .reader
        .as_ref()
        .is_some_and(|rt| is_reader_host(rt, headers, uri))
}

/// A request for a kb the token's grant covers, with its live context.
struct Granted<'a> {
    name: String,
    ctx: &'a KbContext,
}

async fn serve(
    state: &Arc<KbHandles>,
    rt: &Arc<ReaderRuntime>,
    peer: Option<IpAddr>,
    method: &Method,
    headers: &HeaderMap,
    uri: &Uri,
) -> Response<Body> {
    let client = client_ip(peer, headers, &state.origin.trusted_proxies.load());
    let key = limiter_key(client);

    // Only a WELL-SHAPED token that matches nothing live counts against the
    // per-client failure budget (a guess). Everything else that is not a
    // reader URL (a favicon fetch, a scanner's `/robots.txt`, a stray POST)
    // is a plain 404 that costs nothing, and a request whose token validates
    // is never refused by this budget, so a noisy neighbour behind the same
    // address cannot lock the owner out.
    let miss = |why: &'static str| -> Response<Body> {
        tracing::debug!(target: "kb_server::reader", reason = why, client = %key, "reader request denied");
        not_found()
    };

    if method != Method::GET && method != Method::HEAD {
        return miss("method");
    }
    let path = uri.path();
    let Some(after) = path.strip_prefix("/r/") else {
        return miss("path");
    };
    let (token, tail) = match after.find('/') {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, ""),
    };
    if !reader_tokens::token_shape_ok(token) {
        return miss("token-shape");
    }

    // The token store re-stats its directory at most every few seconds;
    // that touches the filesystem, so hop off the async worker when due.
    let store = Arc::clone(&rt.store);
    let snapshot = if store.due() {
        // A panicked or cancelled task is `None`: deny, never allow.
        tokio::task::spawn_blocking(move || store.snapshot())
            .await
            .unwrap_or_default()
    } else {
        store.snapshot()
    };
    let Some(records) = snapshot else {
        return miss("store-denied");
    };

    // Constant-time compare against EVERY stored hash; no early exit, so the
    // time taken does not depend on which record (if any) matched. Two
    // records with the same hash are only honoured when BOTH are live.
    let presented = reader_tokens::hash_token(token);
    let now = chrono::Utc::now().timestamp();
    let mut matched: Option<&TokenRecord> = None;
    let mut all_live = true;
    for rec in records.iter() {
        if timing_safe_eq(&presented, &rec.sha256) {
            all_live &= rec.is_live(now);
            matched = Some(rec);
        }
    }
    let rec = match matched {
        Some(r) if all_live => r,
        other => {
            // A known token that is dead is a lost or leaked link still being
            // tried: worth an INFO line (the id, never the token).
            if let Some(r) = other {
                let why = if r.revoked { "revoked" } else { "expired" };
                tracing::info!(target: "kb_server::reader", token_id = %r.id, client = %key, reason = why, "reader request with a dead token");
            }
            if let Err(retry) = rt.fail_limiter.consume(&key) {
                return too_many(retry);
            }
            return miss("token");
        }
    };

    if let Err(retry) = rt.token_limiter.consume(&rec.id) {
        tracing::info!(target: "kb_server::reader", token_id = %rec.id, client = %key, status = 429u16, "reader request throttled");
        return too_many(retry);
    }
    if let Some(snapshot) = rt.touch(&rec.id, now) {
        let dir = rt.state_dir.clone();
        // Informational and best-effort: a write failure never affects the
        // response.
        tokio::task::spawn_blocking(move || {
            if let Err(e) = reader_tokens::write_last_used(&dir, &snapshot) {
                tracing::debug!(target: "kb_server::reader", error = %e, "could not persist reader last-use");
            }
        });
    }

    let Some(route) = parse_tail(tail) else {
        return miss("route");
    };
    let Some(root) = view::root_prefix(path) else {
        return miss("route");
    };
    let links = Links::new(root.clone());

    // The grant: the token's own list, within the ceiling, each kb present
    // and not an agent-memory corpus. An empty grant answers 404 like any
    // other miss (and is not a budget-burning probe: the token is valid).
    let mut grant: Vec<Granted<'_>> = Vec::new();
    let mut seen = BTreeSet::new();
    for name in &rec.kbs {
        if !rt.allowed.contains(name) || !seen.insert(name.clone()) {
            continue;
        }
        if let Some((_, ctx)) = state.kbs.iter().find(|(k, _)| k.as_str() == name) {
            if ctx.memory_scope.is_none() {
                grant.push(Granted {
                    name: name.clone(),
                    ctx,
                });
            }
        }
    }
    grant.sort_by(|a, b| a.name.cmp(&b.name));
    // A valid token that grants nothing right now (every kb dropped from the
    // ceiling, or gone) is a plain 404 on every route, like any other miss.
    if grant.is_empty() {
        return miss("empty-grant");
    }

    let (resp, what, kb_for_log) = match &route {
        Route::Home => (home_page(&grant, &links).await, "home", String::new()),
        Route::Kb(kb) => (
            match grant.iter().find(|g| &g.name == kb) {
                Some(g) => list_page(rt, g, &links, uri).await,
                None => not_found(),
            },
            "list",
            kb.clone(),
        ),
        Route::Search(kb) => (
            match grant.iter().find(|g| &g.name == kb) {
                Some(g) => search_page(g, &links, uri).await,
                None => not_found(),
            },
            "search",
            kb.clone(),
        ),
        Route::Doc(kb, id) => (
            match grant.iter().find(|g| &g.name == kb) {
                Some(g) => doc_page(rt, g, id, &links, &root).await,
                None => not_found(),
            },
            "doc",
            kb.clone(),
        ),
    };
    // The audit trail: who (token id, never the token), from where, what.
    tracing::info!(
        target: "kb_server::reader",
        token_id = %rec.id,
        client = %key,
        route = what,
        kb = %kb_for_log,
        status = resp.status().as_u16(),
        "reader request"
    );
    resp
}

/// May a row be shown? Defence in depth beside the corpus grant: a row in a
/// memory category is never shown even inside a granted corpus.
fn visible(doc: &DocSummary) -> bool {
    !doc.kb_category
        .as_deref()
        .is_some_and(|c| c.starts_with("memory"))
}

fn entry(
    kb: &str,
    d: &DocSummary,
    rules: Option<&kb_core::scrub::OutboundCache>,
) -> view::DocEntry {
    view::DocEntry {
        kb: kb.to_string(),
        id: d.id.clone(),
        title: reader_html::redact_text(&d.title, rules),
        mtime: d.mtime_unix,
        summary: d
            .summary
            .as_deref()
            .map(|s| reader_html::redact_text(s, rules)),
    }
}

fn recency(d: &DocSummary) -> i64 {
    d.mtime_unix.or(d.indexed_at_unix).unwrap_or(0)
}

async fn home_page(grant: &[Granted<'_>], links: &Links) -> Response<Body> {
    let mut kbs = Vec::new();
    let mut pool: Vec<(i64, String, view::DocEntry)> = Vec::new();
    for g in grant {
        let rows = match crate::routes::docs::gallery_snapshot(g.ctx).await {
            Ok((rows, _)) => rows,
            Err(_) => return server_error(),
        };
        let rules = g.ctx.outbound.as_deref();
        let mut count = 0usize;
        for r in rows.iter().filter(|r| visible(&r.doc)) {
            count += 1;
            pool.push((
                recency(&r.doc),
                r.doc.id.clone(),
                entry(&g.name, &r.doc, rules),
            ));
        }
        kbs.push(view::KbEntry {
            name: g.name.clone(),
            count,
        });
    }
    pool.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    pool.truncate(HOME_RECENT);
    let v = view::HomeView {
        kbs,
        recent: pool.into_iter().map(|(_, _, e)| e).collect(),
    };
    page(view::render_home(links, &v))
}

fn query_pair(uri: &Uri, key: &str) -> Option<String> {
    form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

async fn list_page(
    rt: &ReaderRuntime,
    g: &Granted<'_>,
    links: &Links,
    uri: &Uri,
) -> Response<Body> {
    let page_no = query_pair(uri, "page")
        .and_then(|p| p.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_PAGE);
    let rows = match crate::routes::docs::gallery_snapshot(g.ctx).await {
        Ok((rows, _)) => rows,
        Err(_) => return server_error(),
    };
    let mut docs: Vec<&DocSummary> = rows.iter().map(|r| &r.doc).filter(|d| visible(d)).collect();
    docs.sort_by(|a, b| {
        recency(b)
            .cmp(&recency(a))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.id.cmp(&b.id))
    });
    let size = rt.cfg.page_size.clamp(1, 200);
    let total = docs.len();
    let pages = total.div_ceil(size).max(1);
    let page_no = page_no.min(pages);
    let rules = g.ctx.outbound.as_deref();
    let entries = docs
        .into_iter()
        .skip((page_no - 1) * size)
        .take(size)
        .map(|d| entry(&g.name, d, rules))
        .collect();
    page(view::render_list(
        links,
        &view::ListView {
            kb: g.name.clone(),
            entries,
            page: page_no,
            pages,
            total,
        },
    ))
}

/// Keep a query short and free of control characters.
fn clean_query(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(MAX_QUERY_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

async fn search_page(g: &Granted<'_>, links: &Links, uri: &Uri) -> Response<Body> {
    let q = clean_query(&query_pair(uri, "q").unwrap_or_default());
    let mut hits = Vec::new();
    // BM25 runs over the RAW indexed text while redaction only shapes what is
    // shown, so a hit list would confirm a guessed secret. A query that the
    // corpus's own redaction rules would rewrite is therefore answered with no
    // hits at all.
    let rules = g.ctx.outbound.as_deref();
    let probing = reader_html::redact_text(&q, rules) != q;
    if !q.is_empty() && !probing {
        // The FTS index is built lazily (the search route ensures it on every
        // request); a search before it exists is an error, not an empty list.
        if let Err(e) = g.ctx.storage.ensure_fts_index().await {
            tracing::warn!(target: "kb_server::reader", kb = %g.name, error = %e, "reader could not ensure the FTS index");
            return server_error();
        }
        // ONE kb, keyword mode, straight against that kb's storage: never
        // `routes::search::get`, whose `scope=all` fans out over every kb.
        let found = match g
            .ctx
            .storage
            .bm25_query(q.clone(), (SEARCH_HITS * 2) as u32, g.ctx.typo_tolerance)
            .await
        {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!(target: "kb_server::reader", kb = %g.name, error = %e, "reader search failed");
                return server_error();
            }
        };
        hits = found
            .iter()
            .filter(|d| visible(d))
            .take(SEARCH_HITS)
            .map(|d| entry(&g.name, d, rules))
            .collect();
    }
    page(view::render_search(
        links,
        &view::SearchView {
            kb: g.name.clone(),
            q,
            hits,
        },
    ))
}

/// Lexically normalise `p` (no filesystem access): drop `.`, resolve `..`,
/// refuse an absolute or prefix component.
fn normalize(p: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => out.push(c.as_os_str()),
        }
    }
    Some(out)
}

/// Resolve each relative link of a document to the id of a document in the
/// SAME kb (by its stored canonical path), keyed by the href exactly as
/// written. A link that leaves the kb's source root, or names nothing
/// indexed, is simply absent (rendered as text).
async fn resolve_links(
    ctx: &KbContext,
    doc_path: &Path,
    hrefs: &[String],
) -> HashMap<String, String> {
    let Some(dir) = doc_path.parent() else {
        return HashMap::new();
    };
    let mut by_candidate: HashMap<String, Vec<&String>> = HashMap::new();
    for href in hrefs {
        let path_part = href.split(['#', '?']).next().unwrap_or("");
        if path_part.is_empty() || path_part.starts_with('/') {
            continue;
        }
        let decoded = reader_html::percent_decode(path_part);
        if decoded.contains('\0') {
            continue;
        }
        let Some(cand) = normalize(&dir.join(&decoded)) else {
            continue;
        };
        if !cand.starts_with(&ctx.source_path) {
            continue;
        }
        by_candidate
            .entry(cand.to_string_lossy().into_owned())
            .or_default()
            .push(href);
    }
    if by_candidate.is_empty() {
        return HashMap::new();
    }
    let paths: Vec<String> = by_candidate.keys().cloned().collect();
    let docs = ctx
        .storage
        .get_by_source_paths(paths)
        .await
        .unwrap_or_default();
    let mut out = HashMap::new();
    for d in docs.iter().filter(|d| visible(d)) {
        if let Some(hs) = by_candidate.get(&d.path) {
            for h in hs {
                out.insert((*h).clone(), d.id.clone());
            }
        }
    }
    out
}

async fn doc_page(
    rt: &ReaderRuntime,
    g: &Granted<'_>,
    id: &str,
    links: &Links,
    root: &str,
) -> Response<Body> {
    let ctx = g.ctx;
    let row = match ctx.storage.get_by_id(id.to_string()).await {
        Ok(Some(r)) if visible(&r) => r,
        Ok(_) => return not_found(),
        Err(_) => return server_error(),
    };
    let rules = ctx.outbound.as_deref();
    let title = reader_html::redact_text(
        if row.title.trim().is_empty() {
            "Untitled"
        } else {
            &row.title
        },
        rules,
    );
    let stub = |reason: &str| page(view::render_doc_stub(links, &g.name, &title, reason));

    // Confine the read to the kb's source root: the stored path is
    // canonicalised again here, so a symlink swapped in after indexing, or a
    // row pointing elsewhere, cannot walk out.
    let Ok(canon) = tokio::fs::canonicalize(&row.path).await else {
        return not_found();
    };
    if !canon.starts_with(&ctx.source_path) {
        return not_found();
    }
    let Ok(meta) = tokio::fs::metadata(&canon).await else {
        return not_found();
    };
    if !meta.is_file() {
        return not_found();
    }
    // The size gate runs on the RAW file, before anything parses it.
    if meta.len() > rt.cfg.max_doc_bytes {
        return stub("This document is too large to show on this reader.");
    }
    let pipeline = ctx.ext_map.pipeline(&canon);
    if pipeline.is_none() {
        return stub("This kind of document cannot be shown on this reader.");
    }
    let Ok(bytes) = tokio::fs::read(&canon).await else {
        return not_found();
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return stub("This document is not valid text and cannot be shown.");
    };
    let html = if matches!(pipeline, Some(kb_core::extmap::Pipeline::Markdown)) {
        kb_core::markdown::render_page(&text)
    } else {
        text
    };

    let generation = ctx.storage.index_generation();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let key: CacheKey = (
        g.name.clone(),
        row.id.clone(),
        generation,
        mtime,
        meta.len(),
        root.to_string(),
    );
    let cached = rt
        .render_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned();
    let body = match cached {
        Some(b) => b,
        None => {
            let hrefs = reader_html::relative_hrefs(&html);
            let resolved = resolve_links(ctx, &canon, &hrefs).await;
            let outbound = ctx.outbound.clone();
            let kb = g.name.clone();
            let links2 = links.clone();
            let rendered = tokio::task::spawn_blocking(move || {
                let doc_href = |id: &str| links2.doc(&kb, id);
                reader_html::render_body(
                    &html,
                    &RenderCtx {
                        rules: outbound.as_deref(),
                        resolved: &resolved,
                        doc_href: &doc_href,
                        max_data_image_bytes: reader_html::DEFAULT_MAX_DATA_IMAGE_BYTES,
                    },
                )
            })
            .await;
            let body = match rendered {
                Ok(Ok(b)) => Arc::new(b),
                // A strip or rewrite failure is a STUB, never the document.
                Ok(Err(e)) => {
                    tracing::warn!(target: "kb_server::reader", kb = %g.name, doc = %row.id, error = %e, "reader could not render a document: showing a stub");
                    return stub("This document cannot be shown on this reader.");
                }
                Err(_) => return server_error(),
            };
            let mut cache = rt.render_cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.len() >= RENDER_CACHE_MAX {
                cache.clear();
            }
            cache.insert(key, Arc::clone(&body));
            body
        }
    };
    page(view::render_doc(
        links,
        &view::DocView {
            kb: g.name.clone(),
            title,
            mtime: row.mtime_unix,
            body_html: (*body).clone(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_span_redacts_reader_token() {
        assert_eq!(redact_path("/r/kbr_SECRETSECRET/k/a/d/ID"), "/r/_/k/a/d/ID");
        assert_eq!(redact_path("/r/kbr_SECRETSECRET/"), "/r/_/");
        assert_eq!(redact_path("/r/kbr_SECRETSECRET"), "/r/_");
        assert_eq!(redact_path("/api/kbs"), "/api/kbs");
        assert_eq!(redact_path("/rr/x"), "/rr/x");
        assert!(!redact_path("/r/kbr_SECRETSECRET/k").contains("SECRET"));
    }

    #[test]
    fn parse_tail_accepts_exactly_the_documented_routes() {
        assert_eq!(parse_tail(""), Some(Route::Home));
        assert_eq!(parse_tail("/"), Some(Route::Home));
        assert_eq!(parse_tail("/k/a"), Some(Route::Kb("a".into())));
        assert_eq!(parse_tail("/k/a/"), Some(Route::Kb("a".into())));
        assert_eq!(
            parse_tail("/k/a_b-1/search"),
            Some(Route::Search("a_b-1".into()))
        );
        assert_eq!(parse_tail("/k/a/search/"), Some(Route::Search("a".into())));
        assert_eq!(
            parse_tail("/k/a/d/Ab-12"),
            Some(Route::Doc("a".into(), "Ab-12".into()))
        );
        assert_eq!(
            parse_tail("/k/a/d/Ab-12/"),
            Some(Route::Doc("a".into(), "Ab-12".into()))
        );
        for bad in [
            "//",
            "/k",
            "/k/",
            "/k/A",
            "/k/a/b",
            "/k/a/d",
            "/k/a/d/",
            "/k/a/d/x/y",
            "/k/a/d/..",
            "/k/a/d/a.b",
            "/k/a/d/a%2Fb",
            "/k//search",
            "/x",
            "/k/a/search/x",
            "/k/../d/x",
            "k/a",
        ] {
            assert_eq!(parse_tail(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_refusal_is_one_fixed_empty_404() {
        let a = not_found();
        let b = not_found();
        assert_eq!(a.status(), StatusCode::NOT_FOUND);
        assert_eq!(a.headers(), b.headers());
        for h in [
            "content-security-policy",
            "x-content-type-options",
            "referrer-policy",
            "cache-control",
            "x-robots-tag",
            "x-frame-options",
        ] {
            assert!(a.headers().contains_key(h), "{h}");
        }
        assert!(a.headers().get("content-type").is_none());
    }

    #[test]
    fn limiter_blocks_at_the_cap_and_isolates_keys() {
        let l = KeyedLimiter::new(3, Duration::from_secs(60));
        assert!(l.consume("a").is_ok());
        assert!(l.consume("a").is_ok());
        assert!(l.consume("a").is_ok());
        assert!(l.consume("a").is_err());
        assert!(l.consume("b").is_ok(), "another key has its own window");
        assert_eq!(l.hits("a"), 3);
    }

    #[test]
    fn limiter_window_expires() {
        // A window wide enough that a loaded CI box cannot expire it between
        // the two consumes, and a sleep comfortably past it.
        let l = KeyedLimiter::new(1, Duration::from_millis(1500));
        assert!(l.consume("a").is_ok());
        assert!(l.consume("a").is_err());
        std::thread::sleep(Duration::from_millis(1700));
        assert!(l.consume("a").is_ok());
    }

    #[test]
    fn client_ip_trusts_xff_only_from_a_trusted_peer() {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        let proxy: IpAddr = "10.0.0.2".parse().unwrap();
        let outsider: IpAddr = "198.51.100.7".parse().unwrap();
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        assert_eq!(
            client_ip(Some(proxy), &h, &[proxy]),
            Some("203.0.113.9".parse().unwrap())
        );
        // An untrusted peer's XFF is ignored.
        assert_eq!(client_ip(Some(outsider), &h, &[proxy]), Some(outsider));
        // Loopback is a client like any other when it names one.
        assert_eq!(
            client_ip(Some(loopback), &HeaderMap::new(), &[]),
            Some(loopback)
        );
        assert_eq!(client_ip(None, &h, &[proxy]), None);
    }

    #[test]
    fn limiter_keys_collapse_a_v6_prefix() {
        let a: IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:bbbb::9".parse().unwrap();
        let c: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(limiter_key(Some(a)), limiter_key(Some(b)));
        assert_ne!(limiter_key(Some(a)), limiter_key(Some(c)));
        assert_eq!(limiter_key(None), "unknown");
        // An IPv4 peer on a dual-stack socket keys as the IPv4 address, not
        // as one shared `0:0:0:0::/64` bucket.
        let mapped: IpAddr = "::ffff:203.0.113.9".parse().unwrap();
        assert_eq!(limiter_key(Some(mapped)), "203.0.113.9");
        let other: IpAddr = "::ffff:203.0.113.10".parse().unwrap();
        assert_ne!(limiter_key(Some(mapped)), limiter_key(Some(other)));
    }

    #[test]
    fn normalize_resolves_dots_and_refuses_escaping_the_root() {
        assert_eq!(
            normalize(Path::new("a/b/../c/./d")),
            Some(PathBuf::from("a/c/d"))
        );
        assert_eq!(normalize(Path::new("../x")), None);
    }

    #[test]
    fn query_is_capped_and_stripped_of_control_characters() {
        let long = "a".repeat(500);
        assert_eq!(clean_query(&long).chars().count(), MAX_QUERY_CHARS);
        assert_eq!(clean_query("  hi\u{0}\u{7}there \n"), "hithere");
    }
}
