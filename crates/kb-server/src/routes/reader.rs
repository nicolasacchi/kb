//! The reader surface: a second trust boundary, read-only except for one
//! opt-in write.
//!
//! `[reader]` (off by default) gives ONE dedicated Host a hand-rendered,
//! sanitised view of an explicit allowlist of corpora, reached by an
//! unguessable link token in the URL path (`/r/<token>/...`). It exists for
//! browsers that cannot run the SPA (an e-ink reader) and for sharing a link
//! without handing out the operator bearer.
//!
//! THE ONE WRITE. A token whose record carries the comments grant, in a
//! corpus `[reader] comment_corpora` allows, may read the document's public
//! comments and add one (`POST /r/<token>/k/<kb>/d/<id>/comment`, a plain
//! urlencoded form). It is [`comments_granted`] in the token's own record AND
//! in the operator's config, both off by default; everything else about the
//! boundary is unchanged. See `routes::reader_comments`.
//!
//! DISPLAY PREFERENCES. The `Cookie` header is read for ONE thing, the
//! `kbr_view` text-size/article-view preference ([`view::Prefs`]); it never
//! reaches the gate. A preference change (`?fs=`, `?am=`) is answered with a
//! 303 and a `Set-Cookie`, only after the gate has passed.
//!
//! FRAMING. No page may show the reader in a frame, unless `[reader]
//! frame_ancestors` names its origin (an e-reader's own page that keeps a way
//! out above the reader). `ReaderRuntime::finish` then names the origins on
//! every answer, refusals included, and the view cookie is `SameSite=None`.
//!
//! SEARCH. A search answers only from text the link may read: a document is
//! listed only when EVERY word of the query is in its title or body after the
//! corpus `[outbound]` rules were applied, checked with the index's own
//! analyzer ([`boundary::search`]); `headings`, `code` and a kb-prompt are never
//! searched and there is no typo tolerance. Stated limits: among the hits the
//! ORDER is the index's, so it still reflects raw term counts (presence is the
//! property, order is not); the rows examined are those matching ANY word of the
//! query, so a readable document missing from the results can mean about 100
//! better-scoring rows the reader cannot see matched; the check sees tag-less,
//! whitespace-joined text, so a value hidden on a page only by a rule that
//! needs markup, line structure or exact whitespace is hidden on the page and
//! still confirmable by search (write rules that match the plain text); and
//! timing is not hidden. A daemon older than the parser fix indexed a
//! kb-prompt's markup into other columns, a prompt heading into `title` too:
//! `kb reindex` once for a corpus behind `[reader]`. Until then a document
//! indexed before the fix whose title came from a prompt heading is still
//! listed, found and printed under that title (`title` IS searched, justified
//! and shown); search over `body` does not depend on the reindex.
//!
//! WHY IT IS NOT AN `/api` ROUTE. The `/api` tree is one trust tier
//! (invariant #4): admission means full co-operator. A link token is a
//! bearer CAPABILITY over named corpora and nothing else, so it lives
//! outside that tree entirely: it never calls `auth_bearer`,
//! `is_loopback_origin` or `resolve_identity`, grants no identity, and no
//! header (`Remote-User`, `Authorization`, `X-Kb-Token`) is ever read for
//! identity (`Cookie` is read for display preferences only; `Origin` and
//! `Sec-Fetch-Site` only to refuse a foreign form post). The
//! reader Host is refused on `/api`, `/capture` and `/metrics` by
//! `host_guard`, and answered by [`try_serve`] from the top-level fallback
//! before the SPA shell can be.
//!
//! THE GATE ([`serve`]), in order: Host equals `[reader] hostname`
//! (otherwise [`try_serve`] returns `None` and today's fallback runs
//! untouched); GET/HEAD, or POST to the one comment route; the path shape; the token's shape; SHA-256 of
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
//! statuses are 429 on a budget, a bare 500 when a corpus listing fails, the
//! 303 of a preference change or a saved comment, and, ONLY to a token that
//! holds the comments grant, a bare empty 408 and the 409/413/422/429/500
//! pages of the comment form.
//!
//! LOGS. The token never appears in a log line: the request span records the
//! path through [`redact_path`] (`/r/_/...`), and the one INFO audit line per
//! authorised request carries the token ID, never the token. A plain-http hit
//! on the reader Host reaches the reverse proxy BEFORE this daemon sees it;
//! that proxy's own access log (and the cleartext hop) is outside this
//! module's control, so the link must be opened over https only.

use crate::middleware::{effective_host_name_of, normalize_host_label};
use crate::routes::boundary::{
    self, client_ip, confine, grant, limiter_key, match_token, normalize, visible, Granted,
    KeyedLimiter, TokenMatch,
};
use crate::routes::reader_comments as rc;
use crate::routes::reader_render::{self as view, Links, PrefChange, Prefs};
use crate::state::{Boundary, KbContext, KbHandles};
use axum::{
    body::Body,
    http::{header, HeaderMap, HeaderValue, Method, Response, StatusCode, Uri},
};
use kb_core::config::{KbConfig, ReaderSection};
use kb_core::reader_html::{self, RenderCtx};
use kb_core::reader_tokens::{self, TokenRecord, TokenStore};
use kb_core::review::{self, ReviewFile};
use kb_core::storage::lance::DocSummary;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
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
/// server-side sanitiser, not the header, is the control. With `[reader]
/// frame_ancestors` set, its last directive names those origins instead.
pub const READER_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; \
form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// [`READER_CSP`] with the configured origins allowed to frame the reader, or
/// `None` when no origin is (the default). Validation accepts exact origins
/// only, so the value is always a legal header; if it were not, the reader
/// would stay unframeable.
fn framed_csp(origins: &[String]) -> Option<HeaderValue> {
    if origins.is_empty() {
        return None;
    }
    let ancestors = format!("frame-ancestors {}", origins.join(" "));
    let policy = READER_CSP.replace("frame-ancestors 'none'", &ancestors);
    HeaderValue::from_str(&policy).ok()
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
    /// `[reader] comment_corpora` within the purged `allowed` set: where a
    /// token with the comments grant may read and add comments.
    pub comment_allowed: BTreeSet<String>,
    /// The policy that replaces [`READER_CSP`] when `[reader]
    /// frame_ancestors` names an origin.
    framed_csp: Option<HeaderValue>,
    token_limiter: KeyedLimiter,
    fail_limiter: KeyedLimiter,
    comment_limiter: KeyedLimiter,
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
    /// May a page on another origin show the reader in a frame?
    fn framed(&self) -> bool {
        self.framed_csp.is_some()
    }

    /// The last step of EVERY answer of the reader surface: with `[reader]
    /// frame_ancestors` set, name those origins in the policy and drop
    /// `X-Frame-Options`, which knows no origins and would still forbid the
    /// frame in a browser that honours it. Without it the answer is untouched.
    /// Applied here and not where an answer is built, so that no refusal can
    /// be told apart by a missing or different header.
    fn finish(&self, mut resp: Response<Body>) -> Response<Body> {
        if let Some(csp) = &self.framed_csp {
            let h = resp.headers_mut();
            h.insert(header::CONTENT_SECURITY_POLICY, csp.clone());
            h.remove(header::X_FRAME_OPTIONS);
        }
        resp
    }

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
        let comment_allowed: BTreeSet<String> = r
            .comment_corpora
            .iter()
            .filter(|c| allowed.contains(*c))
            .cloned()
            .collect();
        let dir = if r.tokens_dir.trim().is_empty() {
            state_dir.join("reader-tokens")
        } else {
            PathBuf::from(r.tokens_dir.trim())
        };
        Some(Self {
            hostname,
            cfg: r.clone(),
            allowed,
            comment_allowed,
            framed_csp: framed_csp(&r.frame_ancestors),
            store: Arc::new(TokenStore::new(&reader_tokens::READER, dir)),
            token_limiter: KeyedLimiter::new(r.rate_per_minute, Duration::from_secs(60)),
            fail_limiter: KeyedLimiter::new(r.fail_per_minute, Duration::from_secs(60)),
            comment_limiter: KeyedLimiter::new(r.comments_per_hour, Duration::from_secs(3600)),
            render_cache: Mutex::new(HashMap::new()),
            state_dir: state_dir.to_path_buf(),
            last_used: Mutex::new(LastUsed {
                map: reader_tokens::read_last_used(&reader_tokens::READER, state_dir),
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

/// The fixed header set of a reader answer. [`ReaderRuntime::finish`] adjusts
/// the two framing headers when `[reader] frame_ancestors` is set.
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
fn not_found() -> Response<Body> {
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

/// May this token read and add comments in `kb`? Both halves are required:
/// the token's own grant and the operator's corpus allowlist. Only ever
/// called for a kb already in the token's read grant, so memory-scope corpora
/// and corpora outside `[reader] corpora` are excluded structurally, before
/// it. THE one predicate, used by the document display and the POST.
fn comments_granted(rt: &ReaderRuntime, rec: &TokenRecord, kb: &str) -> bool {
    rec.comments && rt.comment_allowed.contains(kb)
}

fn server_error() -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
    apply_headers(&mut resp);
    resp
}

fn page(body: String) -> Response<Body> {
    page_status(StatusCode::OK, body)
}

fn page_status(status: StatusCode, body: String) -> Response<Body> {
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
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
    /// `POST .../d/<id>/comment`: the only route that answers a POST.
    Comment(String, String),
}

pub(crate) fn kb_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

pub(crate) fn doc_id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Parse what follows the token: `""`/`/`, `/k/{kb}[/]`, `/k/{kb}/search[/]`,
/// `/k/{kb}/d/{id}[/]`, `/k/{kb}/d/{id}/comment[/]`. Anything else (empty middle segments, dots, extra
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
        ["k", kb, "d", id, "comment"] if kb_name_ok(kb) && doc_id_ok(id) => {
            Some(Route::Comment((*kb).to_string(), (*id).to_string()))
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
    body: Body,
) -> Option<Response<Body>> {
    let rt = state.reader.as_ref()?;
    if !is_reader_host(state, headers, uri) {
        return None;
    }
    let resp = serve(state, rt, peer, method, headers, uri, body).await;
    Some(rt.finish(resp))
}

/// The Host decision is `OriginConfig::boundary_of`, the one place a request
/// Host is compared with the reader name.
fn is_reader_host(state: &KbHandles, headers: &HeaderMap, uri: &Uri) -> bool {
    state
        .origin
        .boundary_of(effective_host_name_of(headers, uri))
        == Boundary::Reader
}

/// Is this request addressed to the reader Host? Used by the one route that
/// is registered before the fallback (`/healthz`).
pub fn addressed_to_reader(state: &KbHandles, headers: &HeaderMap, uri: &Uri) -> bool {
    state.reader.is_some() && is_reader_host(state, headers, uri)
}

/// The uniform 404 when the request is addressed to the reader Host, `None`
/// otherwise: `/healthz` answers a link holder like any unknown path there,
/// not with the daemon's name and kb count.
pub fn refuse_on_reader_host(
    state: &KbHandles,
    headers: &HeaderMap,
    uri: &Uri,
) -> Option<Response<Body>> {
    let rt = state.reader.as_ref()?;
    is_reader_host(state, headers, uri).then(|| rt.finish(not_found()))
}

async fn serve(
    state: &Arc<KbHandles>,
    rt: &Arc<ReaderRuntime>,
    peer: Option<IpAddr>,
    method: &Method,
    headers: &HeaderMap,
    uri: &Uri,
    body: Body,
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

    let is_post = method == Method::POST;
    if method != Method::GET && method != Method::HEAD && !is_post {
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
    if !reader_tokens::token_shape_ok(&reader_tokens::READER, token) {
        return miss("token-shape");
    }

    // The token store re-stats its directory at most every few seconds;
    // that touches the filesystem, so `boundary::snapshot` hops off the async
    // worker when due. A panicked or cancelled task denies, never allows.
    let Some(records) = boundary::snapshot(&rt.store).await else {
        return miss("store-denied");
    };

    // Constant-time compare against EVERY stored hash; no early exit, so the
    // time taken does not depend on which record (if any) matched. Two
    // records with the same hash are only honoured when BOTH are live.
    let presented = reader_tokens::hash_token(token);
    let now = chrono::Utc::now().timestamp();
    let rec = match match_token(&records, rt.store.family(), &presented, now) {
        TokenMatch::Live(r) => r,
        other => {
            // A known token that is dead is a lost or leaked link still being
            // tried: worth an INFO line (the id, never the token).
            if let TokenMatch::Dead(r) = other {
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
            if let Err(e) = reader_tokens::write_last_used(&reader_tokens::READER, &dir, &snapshot)
            {
                tracing::debug!(target: "kb_server::reader", error = %e, "could not persist reader last-use");
            }
        });
    }

    let Some(route) = parse_tail(tail) else {
        return miss("route");
    };
    // A POST is only ever the comment form; a GET is anything but it.
    if is_post != matches!(route, Route::Comment(..)) {
        return miss("method");
    }
    let Some(root) = view::root_prefix(path) else {
        return miss("route");
    };
    let links = Links::new(root.clone());

    // The grant: the token's own list, within the ceiling, each kb present
    // and not an agent-memory corpus. An empty grant answers 404 like any
    // other miss (and is not a budget-burning probe: the token is valid).
    let grant = grant(&rec.kbs, &rt.allowed, state);
    // A valid token that grants nothing right now (every kb dropped from the
    // ceiling, or gone) is a plain 404 on every route, like any other miss.
    if grant.is_empty() {
        return miss("empty-grant");
    }

    // Display preferences from the cookie: read only after the gate, never
    // consulted by it.
    let prefs = Prefs::from_headers(headers);
    if !is_post {
        if let Some(change) = PrefChange::from_query(uri.query()) {
            let bare_home = matches!(route, Route::Home) && !path.ends_with('/');
            let in_grant = |kb: &String| grant.iter().any(|g| &g.name == kb);
            let target = match &route {
                // The slash-less home's relative root is the token itself; a
                // `Location` built from it would put the token in a header.
                Route::Home if bare_home => None,
                Route::Home => Some(links.home()),
                Route::Kb(kb) if in_grant(kb) => {
                    let page_no = query_pair(uri, "page")
                        .and_then(|p| p.trim().parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, MAX_PAGE);
                    Some(if page_no > 1 {
                        links.kb_page(kb, page_no)
                    } else {
                        links.kb(kb)
                    })
                }
                Route::Search(kb) if in_grant(kb) => {
                    let q = clean_query(&query_pair(uri, "q").unwrap_or_default());
                    let mut loc = links.search(kb);
                    if !q.is_empty() {
                        loc.push('?');
                        loc.push_str(
                            &form_urlencoded::Serializer::new(String::new())
                                .append_pair("q", &q)
                                .finish(),
                        );
                    }
                    Some(loc)
                }
                Route::Doc(kb, id) if in_grant(kb) => Some(links.doc(kb, id)),
                _ => None,
            };
            if let Some(mut loc) = target {
                if change.at_end {
                    loc.push_str("#kbr-view");
                }
                let cookie = change.apply(prefs).set_cookie(rt.framed());
                if let Some(resp) = see_other(&loc, Some(&cookie)) {
                    tracing::info!(
                        target: "kb_server::reader",
                        token_id = %rec.id,
                        client = %key,
                        route = "prefs",
                        status = 303u16,
                        "reader request"
                    );
                    return resp;
                }
            }
        }
    }

    let (resp, what, kb_for_log) = match &route {
        Route::Home => (
            home_page(&grant, &links, prefs).await,
            "home",
            String::new(),
        ),
        Route::Kb(kb) => (
            match grant.iter().find(|g| &g.name == kb) {
                Some(g) => list_page(rt, g, &links, uri, prefs).await,
                None => not_found(),
            },
            "list",
            kb.clone(),
        ),
        Route::Search(kb) => (
            match grant.iter().find(|g| &g.name == kb) {
                Some(g) => search_page(g, &links, uri, prefs).await,
                None => not_found(),
            },
            "search",
            kb.clone(),
        ),
        Route::Doc(kb, id) => (
            match grant.iter().find(|g| &g.name == kb) {
                Some(g) => doc_page(state, rt, rec, g, id, &links, &root, uri, prefs).await,
                None => not_found(),
            },
            "doc",
            kb.clone(),
        ),
        Route::Comment(kb, id) => (
            match grant.iter().find(|g| &g.name == kb) {
                Some(g) if comments_granted(rt, rec, &g.name) => {
                    comment_post(state, rt, rec, g, id, &links, prefs, headers, body, &key).await
                }
                _ => miss("comment-not-granted"),
            },
            "comment",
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

/// `303 See Other` to a relative `Location`, optionally with a `Set-Cookie`
/// (the view cookie). `None` only when either is not a legal header value.
fn see_other(location: &str, set_cookie: Option<&str>) -> Option<Response<Body>> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::SEE_OTHER;
    apply_headers(&mut resp);
    resp.headers_mut()
        .insert(header::LOCATION, HeaderValue::from_str(location).ok()?);
    if let Some(cookie) = set_cookie {
        resp.headers_mut()
            .append(header::SET_COOKIE, HeaderValue::from_str(cookie).ok()?);
    }
    Some(resp)
}

/// How far before the stored excerpt's cap a SHOWN excerpt must end.
const EXCERPT_SAFE_MARGIN: usize = 100;

/// The excerpt shown with a row: the stored excerpt through the corpus rules,
/// then (only when rules are in play and the stored excerpt is at its cap)
/// cut so the unmatched tail never reaches the page, on a character boundary.
///
/// The stored excerpt is the first `BODY_EXCERPT_MAX_CHARS` characters of the
/// raw body, cut BEFORE any rule ran, so a value that straddles that cut no
/// longer matches its rule (`123-45-67` of an SSN) and would be printed. The
/// straddling fragment is always the SUFFIX of the redacted text (everything
/// before it was matched whole, and redaction only rewrites matches), so the
/// shown text is the redacted text MINUS its last `EXCERPT_SAFE_MARGIN`
/// characters, and never more than the cap minus the margin. Measuring back
/// from the end matters when redaction SHRINKS the text (an empty or short
/// replacement): a cut taken from the start would land inside the fragment.
/// Stated residue: a withheld value longer than the margin that straddles the
/// stored cut can still leave a fragment.
pub(crate) fn shown_excerpt(stored: &str, rules: Option<&kb_core::scrub::OutboundCache>) -> String {
    let redacted = reader_html::redact_text(stored, rules);
    let ruled = rules.is_some_and(|c| !c.rules.is_empty());
    let cap = kb_core::parser::BODY_EXCERPT_MAX_CHARS;
    if !ruled || stored.chars().count() < cap {
        return redacted;
    }
    let keep = redacted
        .chars()
        .count()
        .saturating_sub(EXCERPT_SAFE_MARGIN)
        .min(cap.saturating_sub(EXCERPT_SAFE_MARGIN));
    redacted
        .chars()
        .take(keep)
        .collect::<String>()
        .trim_end()
        .to_string()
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
        summary: d.summary.as_deref().map(|s| shown_excerpt(s, rules)),
    }
}

fn recency(d: &DocSummary) -> i64 {
    d.mtime_unix.or(d.indexed_at_unix).unwrap_or(0)
}

async fn home_page(grant: &[Granted<'_>], links: &Links, prefs: Prefs) -> Response<Body> {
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
    page(view::render_home(links, prefs, &v))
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
    prefs: Prefs,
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
        prefs,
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

async fn search_page(g: &Granted<'_>, links: &Links, uri: &Uri, prefs: Prefs) -> Response<Body> {
    let q = clean_query(&query_pair(uri, "q").unwrap_or_default());
    let mut hits = Vec::new();
    let rules = g.ctx.outbound.as_deref();
    if !q.is_empty() {
        // ONE kb, keyword mode, straight against that kb's storage: never
        // `routes::search::get`, whose `scope=all` fans out over every kb. The
        // shared floor answers only from text the link may read (a query the
        // corpus rules would rewrite, `probing`, simply has no hits).
        let found = match boundary::search(g.ctx, &q, SEARCH_HITS).await {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!(target: "kb_server::reader", kb = %g.name, error = %e, "reader search failed");
                return server_error();
            }
        };
        if found.probing || found.dropped {
            // Flags only, never the query text: `dropped` means a row held every
            // query term in its raw text and the rules withheld one of them.
            tracing::debug!(target: "kb_server::reader", kb = %g.name, probing = found.probing, dropped = found.dropped, "reader search withheld hits");
        }
        hits = found
            .hits
            .iter()
            .map(|d| entry(&g.name, d, rules))
            .collect();
    }
    page(view::render_search(
        links,
        prefs,
        &view::SearchView {
            kb: g.name.clone(),
            q,
            hits,
        },
    ))
}

/// Resolve each relative link of a document to the id of a document in the
/// SAME kb (by its stored canonical path), keyed by the href exactly as
/// written. A link that leaves the kb's source root, or names nothing
/// indexed, is simply absent (rendered as text).
pub(crate) async fn resolve_links(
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

/// A document row that is allowed to be opened, with its confined file.
struct DocFile {
    row: DocSummary,
    canon: PathBuf,
    meta: std::fs::Metadata,
}

/// Find the document and confine it to the kb's source root: the row must be
/// visible, its stored path is canonicalised again here (so a symlink swapped
/// in after indexing, or a row pointing elsewhere, cannot walk out), inside
/// `source_path`, and a regular file. Shared by the GET page and the comment
/// POST, so "can comment" can never be wider than "can open".
async fn resolve_doc(g: &Granted<'_>, id: &str) -> Result<DocFile, Response<Body>> {
    let ctx = g.ctx;
    let row = match ctx.storage.get_by_id(id.to_string()).await {
        Ok(Some(r)) if visible(&r) => r,
        Ok(_) => return Err(not_found()),
        Err(_) => return Err(server_error()),
    };
    let Ok(boundary::Confined { canon, meta }) = confine(&ctx.source_path, &row.path).await else {
        return Err(not_found());
    };
    Ok(DocFile { row, canon, meta })
}

/// The cheap part of "would `doc_page` show this document": the size gate,
/// a known kind, and valid UTF-8. (A sanitiser failure on a document that
/// passes these is not predicted here.)
async fn showable(rt: &ReaderRuntime, g: &Granted<'_>, doc: &DocFile) -> bool {
    if doc.meta.len() > rt.cfg.max_doc_bytes {
        return false;
    }
    if g.ctx.ext_map.pipeline(&doc.canon).is_none() {
        return false;
    }
    match tokio::fs::read(&doc.canon).await {
        Ok(bytes) => std::str::from_utf8(&bytes).is_ok(),
        Err(_) => false,
    }
}

fn doc_title(row: &DocSummary, rules: Option<&kb_core::scrub::OutboundCache>) -> String {
    reader_html::redact_text(
        if row.title.trim().is_empty() {
            "Untitled"
        } else {
            &row.title
        },
        rules,
    )
}

#[allow(clippy::too_many_arguments)]
async fn doc_page(
    state: &Arc<KbHandles>,
    rt: &ReaderRuntime,
    rec: &TokenRecord,
    g: &Granted<'_>,
    id: &str,
    links: &Links,
    root: &str,
    uri: &Uri,
    prefs: Prefs,
) -> Response<Body> {
    let ctx = g.ctx;
    let DocFile { row, canon, meta } = match resolve_doc(g, id).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let rules = ctx.outbound.as_deref();
    let title = doc_title(&row, rules);
    let stub = |reason: &str| {
        page(view::render_doc_stub(
            links, prefs, &g.name, &row.id, &title, reason,
        ))
    };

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
                        print_external_urls: true,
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
    let comments = if comments_granted(rt, rec, &g.name) {
        Some(comments_view(state, g, rec, &row.id, links, uri, rules))
    } else {
        None
    };
    page(view::render_doc(
        links,
        prefs,
        &view::DocView {
            kb: g.name.clone(),
            id: row.id.clone(),
            title,
            mtime: row.mtime_unix,
            body_html: (*body).clone(),
            comments,
        },
    ))
}

/// The comments section of a document, for a token that holds the grant.
/// Public comments only (see `reader_comments::build_view`).
fn comments_view(
    state: &KbHandles,
    g: &Granted<'_>,
    rec: &TokenRecord,
    id: &str,
    links: &Links,
    uri: &Uri,
    rules: Option<&kb_core::scrub::OutboundCache>,
) -> view::CommentsView {
    let own = reader_tokens::reader_user(&rec.label, &rec.id);
    let action = format!("{}/comment", links.doc(&g.name, id));
    let path = state.paths.kb_review_file(&g.ctx.kb_name, id);
    let sent = query_pair(uri, "sent");
    match review::load(&path) {
        Ok(Some(file)) => rc::build_view(
            &file,
            &own,
            rules,
            sent.as_deref(),
            action,
            view::FormView::default(),
        ),
        Ok(None) => rc::build_view(
            &ReviewFile::empty_skeleton(&g.ctx.kb_name, id, ""),
            &own,
            rules,
            None,
            action,
            view::FormView::default(),
        ),
        Err(e) => {
            tracing::warn!(target: "kb_server::reader", kb = %g.name, doc = %id, error = %e, "reader could not load comments");
            view::CommentsView {
                unavailable: true,
                as_user: own,
                action,
                ..Default::default()
            }
        }
    }
}

/// The comment page for a refused submit, only ever sent to a granted token.
#[allow(clippy::too_many_arguments)]
fn comment_refusal(
    status: StatusCode,
    links: &Links,
    prefs: Prefs,
    g: &Granted<'_>,
    id: &str,
    title: &str,
    own: &str,
    message: String,
    form: Option<view::FormView>,
) -> Response<Body> {
    page_status(
        status,
        view::render_comment_error(
            links,
            prefs,
            &view::CommentErrorView {
                kb: g.name.clone(),
                id: id.to_string(),
                title: title.to_string(),
                message,
                as_user: own.to_string(),
                action: format!("{}/comment", links.doc(&g.name, id)),
                form,
            },
        ),
    )
}

/// `POST .../d/<id>/comment`. The caller has already established the token,
/// the grant and `comments_granted`; what follows is the rest of the gate in
/// order (origin, content type, document, body) and then the write. Steps
/// that precede the body refuse with the uniform 404.
#[allow(clippy::too_many_arguments)]
async fn comment_post(
    state: &Arc<KbHandles>,
    rt: &ReaderRuntime,
    rec: &TokenRecord,
    g: &Granted<'_>,
    id: &str,
    links: &Links,
    prefs: Prefs,
    headers: &HeaderMap,
    body: Body,
    key: &str,
) -> Response<Body> {
    if !rc::post_origin_ok(headers, &rt.hostname) {
        let olen = headers
            .get(header::ORIGIN)
            .map(|v| v.as_bytes().len())
            .unwrap_or(0);
        tracing::info!(target: "kb_server::reader", token_id = %rec.id, client = %key, reason = "origin", origin_len = olen, "reader comment refused");
        return not_found();
    }
    if !rc::is_form_content_type(headers) {
        tracing::debug!(target: "kb_server::reader", reason = "content-type", "reader comment refused");
        return not_found();
    }
    let doc = match resolve_doc(g, id).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    // Commenting is never wider than showing: a document the page would
    // replace with a stub takes no comment (uniform 404).
    if !showable(rt, g, &doc).await {
        return not_found();
    }
    let title = doc_title(&doc.row, g.ctx.outbound.as_deref());
    let own = reader_tokens::reader_user(&rec.label, &rec.id);
    let too_large = || {
        comment_refusal(
            StatusCode::PAYLOAD_TOO_LARGE,
            links,
            prefs,
            g,
            id,
            &title,
            &own,
            "That comment is too large to send.".to_string(),
            None,
        )
    };
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|n| n > rc::MAX_FORM_BYTES as u64) {
        return too_large();
    }
    let bytes = match tokio::time::timeout(
        rc::BODY_READ_TIMEOUT,
        axum::body::to_bytes(body, rc::MAX_FORM_BYTES),
    )
    .await
    {
        Err(_) => {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::REQUEST_TIMEOUT;
            apply_headers(&mut resp);
            return resp;
        }
        Ok(Err(_)) => return too_large(),
        Ok(Ok(b)) => b,
    };

    let (sub, problem) = rc::parse_form(&bytes);
    let form = view::FormView {
        text: sub.text.clone(),
        quote: sub.quote.clone(),
    };
    if let Some(message) = problem {
        return comment_refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            links,
            prefs,
            g,
            id,
            &title,
            &own,
            message,
            Some(form),
        );
    }
    let chars = sub.text.chars().count();
    let stored = rc::compose_body(&sub.text, &sub.quote);
    let outcome = rc::save(state, g.ctx, id, &doc.row.title, rec, stored, || {
        rt.comment_limiter.consume(&rec.id)
    })
    .await;
    let sent_to = |cid: &str| {
        let loc = format!("{}?sent={cid}#kbr-c-{cid}", links.doc(&g.name, id));
        see_other(&loc, None).unwrap_or_else(server_error)
    };
    match outcome {
        rc::SaveOutcome::Created(cid) => {
            tracing::info!(target: "kb_server::reader", token_id = %rec.id, client = %key, kb = %g.name, doc = %id, comment_id = %cid, chars, "reader comment added");
            sent_to(&cid)
        }
        rc::SaveOutcome::Duplicate(cid) => {
            tracing::info!(target: "kb_server::reader", token_id = %rec.id, client = %key, kb = %g.name, doc = %id, comment_id = %cid, duplicate = true, "reader comment repeated");
            sent_to(&cid)
        }
        rc::SaveOutcome::Capped => comment_refusal(
            StatusCode::CONFLICT,
            links,
            prefs,
            g,
            id,
            &title,
            &own,
            format!(
                "This document already has {} open comments from reader links. Some need to be resolved before more can be added.",
                rc::MAX_OPEN_READER_COMMENTS_PER_DOC
            ),
            Some(form),
        ),
        rc::SaveOutcome::Budget(retry) => {
            let minutes = retry.div_ceil(60).max(1);
            let mut resp = comment_refusal(
                StatusCode::TOO_MANY_REQUESTS,
                links,
                prefs,
                g,
                id,
                &title,
                &own,
                format!(
                    "Too many comments from this link for now. Try again in about {minutes} minutes."
                ),
                Some(form),
            );
            if let Ok(v) = HeaderValue::from_str(&retry.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, v);
            }
            resp
        }
        rc::SaveOutcome::Failed => comment_refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            links,
            prefs,
            g,
            id,
            &title,
            &own,
            "The comment could not be saved. Your text is still in the form below: try sending it again."
                .to_string(),
            Some(form),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // GSEARCH review R4 — deleting the `.take(cap - EXCERPT_SAFE_MARGIN)` cut
    // in `shown_excerpt` fails the first two assertions.
    #[test]
    fn shown_excerpt_ends_before_the_stored_cap_and_drops_a_straddling_fragment() {
        let rules =
            kb_core::scrub::OutboundCache::from_section(&kb_core::config::OutboundSection {
                strip_kb_prompt: false,
                redactions: vec![kb_core::config::RegexRule {
                    pattern: r"SECRET-\d+".to_string(),
                    replacement: "[redacted]".to_string(),
                }],
            })
            .expect("one rule yields a cache");
        let cap = kb_core::parser::BODY_EXCERPT_MAX_CHARS;
        // A stored excerpt AT the cap whose tail is the head of a value.
        let stored = format!("{}SECRE", "x".repeat(cap - 5));
        assert_eq!(stored.chars().count(), cap);
        let shown = shown_excerpt(&stored, Some(&rules));
        assert!(!shown.contains("SECRE"), "{shown}");
        assert_eq!(shown.chars().count(), cap - EXCERPT_SAFE_MARGIN);
        // The cut is on a character boundary.
        let wide = "é".repeat(cap);
        assert_eq!(
            shown_excerpt(&wide, Some(&rules)).chars().count(),
            cap - EXCERPT_SAFE_MARGIN
        );
        // A complete value inside the excerpt is still redacted.
        let inside = format!("a SECRET-12 {}", "y".repeat(cap));
        assert!(shown_excerpt(&inside, Some(&rules)).starts_with("a [redacted] "));
        // Below the cap, or with no rules in play, nothing is cut.
        assert_eq!(shown_excerpt("short SECRE", Some(&rules)), "short SECRE");
        assert_eq!(shown_excerpt(&stored, None), stored);
    }

    // GSEARCH review round 2, V2 — redaction SHRINKS the text (an empty
    // replacement), so the stored cut lands inside the redacted text's tail.
    // Keeping `cap - margin` characters from the START would show the nine
    // digits of the cut value; measuring back from the end shows none.
    // Deleting the `saturating_sub(EXCERPT_SAFE_MARGIN)` on the redacted
    // length (keeping only the `.min(cap - margin)`) makes this fail.
    #[test]
    fn shown_excerpt_cuts_the_unmatched_tail_when_redaction_shrinks_the_text() {
        let rules =
            kb_core::scrub::OutboundCache::from_section(&kb_core::config::OutboundSection {
                strip_kb_prompt: false,
                redactions: vec![kb_core::config::RegexRule {
                    pattern: r"ACCT-\d{12}".to_string(),
                    replacement: String::new(),
                }],
            })
            .expect("one rule yields a cache");
        let cap = kb_core::parser::BODY_EXCERPT_MAX_CHARS;
        let stored: String = "ACCT-123456789012".repeat(30).chars().take(cap).collect();
        assert!(stored.ends_with("ACCT-1234"), "{stored}");
        let shown = shown_excerpt(&stored, Some(&rules));
        assert!(
            !shown.contains("1234") && !shown.contains("ACCT"),
            "a fragment of the cut value: {shown:?}"
        );
    }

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
        assert_eq!(
            parse_tail("/k/a/d/Ab-12/comment"),
            Some(Route::Comment("a".into(), "Ab-12".into()))
        );
        assert_eq!(
            parse_tail("/k/a/d/Ab-12/comment/"),
            Some(Route::Comment("a".into(), "Ab-12".into()))
        );
        for bad in [
            "/k/a/d/Ab-12/comments",
            "/k/a/d/Ab-12/comment/x",
            "/k/a/d/Ab-12/Comment",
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
    fn query_is_capped_and_stripped_of_control_characters() {
        let long = "a".repeat(500);
        assert_eq!(clean_query(&long).chars().count(), MAX_QUERY_CHARS);
        assert_eq!(clean_query("  hi\u{0}\u{7}there \n"), "hithere");
    }
}
