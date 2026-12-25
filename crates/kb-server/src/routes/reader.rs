//! The reader surface: a second trust boundary, read-only except for two
//! opt-in grants, comments and reading state.
//!
//! `[reader]` (off by default) gives ONE dedicated Host a hand-rendered,
//! sanitised view of an explicit allowlist of corpora, reached by an
//! unguessable link token in the URL path (`/r/<token>/...`). It exists for
//! browsers that cannot run the SPA (an e-ink reader) and for sharing a link
//! without handing out the operator bearer.
//!
//! PAGES. A document is shown in pages cut on the server
//! (`kb_core::reader_pages`), the same at every text size. `?p=N` names a page
//! from 1, `?h=` a heading a link from another document points at.
//!
//! COMMENTS. A token whose record carries the comments grant, in a corpus
//! `[reader] comment_corpora` allows, may read the public comments of a
//! document, add one on the document or on a section, answer a public one, and
//! resolve or reopen its own (plain urlencoded forms). It is
//! [`comments_granted`] in the token's own record AND in the operator's
//! config, both off by default. See `routes::reader_comments`.
//!
//! READING STATE. A token may keep the place and the read state of ONE user:
//! the one its record names (`reads_as`), when `[reader] reading_users` lists
//! that user and the corpus records reading at all
//! (`reader_tokens::reading_granted`, the one predicate). It is the same state
//! the web app shows. Next and Finished are forms that mark the page being
//! left; opening a document without `?p` goes to the place, or to the start
//! once it is finished. A GET records the visit, which makes an unread
//! document "started, 0%", but moves neither the place nor the percentage nor
//! a mark; HEAD records nothing. Without the grant Next is a plain link, and
//! nothing is recorded or shown. The user name never appears on a page.
//!
//! KEEPING A COPY. `GET /keep` lists the documents a device may want without a
//! network, and `GET .../d/<id>/keep` is one of them with all its pages as
//! JSON. Both record nothing: fetching ahead is not reading. The forms a device
//! sends later say when it happened (`at`) and carry a name (`ref`), so that
//! the newest real time wins and nothing is done twice. See
//! `routes::reader_keep`.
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
//! `Sec-Fetch-Site` only to refuse a foreign form post). The user a token
//! reads as is a key into that user's reading state, not an identity: it
//! opens nothing else. The
//! reader Host is refused on `/api`, `/capture` and `/metrics` by
//! `host_guard`, and answered by [`try_serve`] from the top-level fallback
//! before the SPA shell can be.
//!
//! THE GATE ([`serve`]), in order: Host equals `[reader] hostname`
//! (otherwise [`try_serve`] returns `None` and today's fallback runs
//! untouched); GET/HEAD, or POST to one of the form routes; the path shape; the token's shape; SHA-256 of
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
//! grant, a missing document, a missing comments or reading grant, somebody
//! else's comment, a token whose grant is empty. The only other statuses are
//! 429 on a budget, a bare 500 when a corpus listing or a store fails, the
//! 303 of a preference change, of a document opened at its place and of a
//! form, a bare 413 for a document too large to keep, and, ONLY to a token
//! that holds the grant of the form, a bare empty 408 and the
//! 409/413/422/429/500 pages of the comment forms.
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
use crate::routes::history::tell_read;
use crate::routes::reader_comments as rc;
use crate::routes::reader_keep::{self as rk, Answered, Late, Names};
use crate::routes::reader_render::{self as view, Links, PrefChange, Prefs, Saved, Show};
use crate::state::{Boundary, KbContext, KbHandles};
use axum::{
    body::Body,
    http::{header, HeaderMap, HeaderValue, Method, Response, StatusCode, Uri},
};
use kb_core::config::{KbConfig, ReaderSection};
use kb_core::docs_query::DocRow;
use kb_core::lists::ReadState;
use kb_core::reader_html::{self, RenderCtx};
use kb_core::reader_pages::{self, Pages};
use kb_core::reader_tokens::{self, TokenRecord, TokenStore};
use kb_core::reading::{self, ReadMark, ReadRollup, ReadingPlace, ReadingTurn, TurnSection};
use kb_core::review::{self, Anchor, CommentStatus, ReviewFile, Visibility};
use kb_core::storage::lance::DocSummary;
use kb_core::types::KbName;
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Most documents shown on the home page's "Recent" list.
const HOME_RECENT: usize = 20;
/// Documents shown under "Continue reading". Each is cut into pages to name
/// the page of the place, so the number stays small.
const HOME_GOING_ON: usize = 5;
/// Rows shown under "New answers" and "New since your last visit".
const HOME_NEW: usize = 10;
/// Search hits shown.
const SEARCH_HITS: usize = 20;
/// Search hits shown per collection when all of them are searched.
const SEARCH_ALL_HITS: usize = 10;
/// Tags offered above a collection's list.
const TAGS_OFFERED: usize = 12;
/// Threads shown on the page of my comments.
const MAX_MINE: usize = 50;
/// Longest search query, in characters.
const MAX_QUERY_CHARS: usize = 200;
/// Highest page number honoured.
const MAX_PAGE: usize = 10_000;
/// Bytes of rendered pages kept in memory.
const PAGE_CACHE_BYTES: usize = 24 * 1024 * 1024;
/// Longest body of the forms that carry no text.
const MAX_SMALL_FORM_BYTES: usize = 4 * 1024;
/// The way from a document's own URL (`k/<kb>/d/<id>`, no trailing slash) to
/// the token root: the base its links are written for whenever the pages are
/// needed by another route.
const DOC_ROOT: &str = "../../../";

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

/// `(kb, document, index generation, mtime in ns, size, link root)`.
type CacheKey = (String, String, u64, u128, u64, String);

/// Documents already sanitised and cut into pages, the least recently used
/// dropped first once they hold more than `cap` bytes.
struct PageCache {
    cap: usize,
    bytes: usize,
    clock: u64,
    map: HashMap<CacheKey, CachedPages>,
}

struct CachedPages {
    pages: Arc<Pages>,
    names: Names,
    bytes: usize,
    used: u64,
}

impl PageCache {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            bytes: 0,
            clock: 0,
            map: HashMap::new(),
        }
    }

    fn get(&mut self, key: &CacheKey) -> Option<(Arc<Pages>, Names)> {
        self.clock += 1;
        let hit = self.map.get_mut(key)?;
        hit.used = self.clock;
        Some((Arc::clone(&hit.pages), hit.names))
    }

    fn insert(&mut self, key: CacheKey, pages: Arc<Pages>, names: Names) {
        let bytes = pages.held_bytes();
        // Larger than the whole cache: it would push everything else out and
        // then go itself, on every request.
        if bytes > self.cap {
            return;
        }
        self.clock += 1;
        let entry = CachedPages {
            pages,
            names,
            bytes,
            used: self.clock,
        };
        self.bytes += bytes;
        if let Some(old) = self.map.insert(key, entry) {
            self.bytes -= old.bytes;
        }
        while self.bytes > self.cap {
            let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(e) = self.map.remove(&oldest) {
                self.bytes -= e.bytes;
            }
        }
    }
}

/// The page a link showed last, and when: what the time on a page is taken
/// from when it is left.
struct ShownPage {
    kb: String,
    id: String,
    page: usize,
    at: Instant,
}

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
    page_cache: Mutex<PageCache>,
    /// Per token id, so it holds at most as many entries as there are records.
    shown: Mutex<HashMap<String, ShownPage>>,
    /// The forms with a `ref` that were answered.
    answered: Arc<Answered>,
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
    /// Remember that `token_id` was just shown this page.
    fn note_shown(&self, token_id: &str, kb: &str, id: &str, page: usize) {
        let entry = ShownPage {
            kb: kb.to_string(),
            id: id.to_string(),
            page,
            at: Instant::now(),
        };
        let mut m = self.shown.lock().unwrap_or_else(|e| e.into_inner());
        m.insert(token_id.to_string(), entry);
    }

    /// How long this page has been open on `token_id`'s device, in
    /// milliseconds; 0 when it is not the page shown last. The store caps it:
    /// a device put down with a page open is not reading it.
    fn shown_for(&self, token_id: &str, kb: &str, id: &str, page: usize) -> i64 {
        let m = self.shown.lock().unwrap_or_else(|e| e.into_inner());
        m.get(token_id)
            .filter(|s| s.kb == kb && s.id == id && s.page == page)
            .and_then(|s| i64::try_from(s.at.elapsed().as_millis()).ok())
            .unwrap_or(0)
    }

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
            page_cache: Mutex::new(PageCache::new(PAGE_CACHE_BYTES)),
            shown: Mutex::new(HashMap::new()),
            answered: Arc::new(Answered::open(state_dir)),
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

/// A keep answer. One that is too large is a bare 413.
fn json(v: &impl serde::Serialize) -> Response<Body> {
    let Ok(body) = serde_json::to_vec(v) else {
        return server_error();
    };
    if body.len() > rk::MAX_KEPT_BYTES {
        return too_large_to_keep();
    }
    let mut resp = Response::new(Body::from(body));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    apply_headers(&mut resp);
    resp
}

fn too_large_to_keep() -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::PAYLOAD_TOO_LARGE;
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
    SearchAll,
    /// Every comment of the person who holds the link.
    MyComments,
    /// `POST /comments/seen`.
    CommentsSeen,
    /// The documents a device may keep.
    Keep,
    Kb(String),
    Search(String),
    /// `(kb, document id, what of it)`.
    Doc(String, String, DocRoute),
}

/// What of a document a request asks for.
#[derive(Debug, PartialEq, Eq)]
enum DocRoute {
    Page,
    Contents,
    Comments,
    /// All its pages at once, for a device that keeps them.
    Keep,
    /// `POST .../turn`: the page is read, go to the next one.
    Turn,
    /// `POST .../mark`: mark the document as read or unread.
    Mark,
    /// `POST .../comment`: add a comment.
    Comment,
    /// `POST .../comment/<cid>/reply`.
    Reply(String),
    /// `POST .../comment/<cid>/status`: resolve or reopen my own.
    Status(String),
}

impl Route {
    /// The form routes answer a POST and nothing else; every other route
    /// answers GET and HEAD and nothing else.
    fn is_form(&self) -> bool {
        match self {
            Route::CommentsSeen => true,
            Route::Doc(_, _, d) => !matches!(
                d,
                DocRoute::Page | DocRoute::Contents | DocRoute::Comments | DocRoute::Keep
            ),
            _ => false,
        }
    }

    /// The word for this route in the audit line.
    fn name(&self) -> &'static str {
        match self {
            Route::Home => "home",
            Route::SearchAll | Route::Search(_) => "search",
            Route::MyComments => "my-comments",
            Route::CommentsSeen => "comments-seen",
            Route::Keep => "keep-list",
            Route::Kb(_) => "list",
            Route::Doc(_, _, d) => match d {
                DocRoute::Page => "doc",
                DocRoute::Contents => "contents",
                DocRoute::Comments => "comments",
                DocRoute::Keep => "keep",
                DocRoute::Turn => "turn",
                DocRoute::Mark => "mark",
                DocRoute::Comment => "comment",
                DocRoute::Reply(_) => "reply",
                DocRoute::Status(_) => "status",
            },
        }
    }

    /// The one corpus the route names.
    fn kb(&self) -> Option<&str> {
        match self {
            Route::Kb(kb) | Route::Search(kb) | Route::Doc(kb, _, _) => Some(kb),
            _ => None,
        }
    }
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

/// Parse what follows the token: nothing, `/search`, `/comments[/seen]`,
/// `/keep`, `/k/{kb}[/search]`, or a document `/k/{kb}/d/{id}` with one of the tails of
/// [`DocRoute`]; each with or without a final slash. Anything else (empty
/// middle segments, dots, extra segments, bad characters) is `None`.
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
        ["search"] => Some(Route::SearchAll),
        ["comments"] => Some(Route::MyComments),
        ["comments", "seen"] => Some(Route::CommentsSeen),
        ["keep"] => Some(Route::Keep),
        ["k", kb] if kb_name_ok(kb) => Some(Route::Kb((*kb).to_string())),
        ["k", kb, "search"] if kb_name_ok(kb) => Some(Route::Search((*kb).to_string())),
        ["k", kb, "d", id, rest @ ..] if kb_name_ok(kb) && doc_id_ok(id) => {
            let of = match rest {
                [] => DocRoute::Page,
                ["contents"] => DocRoute::Contents,
                ["comments"] => DocRoute::Comments,
                ["keep"] => DocRoute::Keep,
                ["turn"] => DocRoute::Turn,
                ["mark"] => DocRoute::Mark,
                ["comment"] => DocRoute::Comment,
                ["comment", cid, "reply"] if rc::comment_id_ok(cid) => {
                    DocRoute::Reply((*cid).to_string())
                }
                ["comment", cid, "status"] if rc::comment_id_ok(cid) => {
                    DocRoute::Status((*cid).to_string())
                }
                _ => return None,
            };
            Some(Route::Doc((*kb).to_string(), (*id).to_string(), of))
        }
        _ => None,
    }
}

/// The URL of the page a preference change returns to: `route` with the parts
/// of its query that name what is shown. `None` for a page with no such URL.
fn clean_url(route: &Route, links: &Links, uri: &Uri) -> Option<String> {
    let number = |key: &str| {
        query_pair(uri, key)
            .and_then(|p| p.trim().parse::<usize>().ok())
            .map(|n| n.clamp(1, MAX_PAGE))
    };
    let mut keep: Vec<(&str, String)> = Vec::new();
    let base = match route {
        Route::Home => links.home(),
        Route::MyComments => links.my_comments(),
        Route::SearchAll | Route::Search(_) => {
            let q = clean_query(&query_pair(uri, "q").unwrap_or_default());
            if !q.is_empty() {
                keep.push(("q", q));
            }
            match route {
                Route::Search(kb) => links.search(kb),
                _ => links.search_all(),
            }
        }
        Route::Kb(kb) => {
            let show = query_pair(uri, "show").and_then(|s| Show::parse(&s));
            if let Some(s) = show.filter(|s| *s != Show::All) {
                keep.push(("show", s.as_str().to_string()));
            }
            if let Some(t) = query_pair(uri, "tag").filter(|t| tag_ok(t)) {
                keep.push(("tag", t));
            }
            if let Some(n) = number("page").filter(|n| *n > 1) {
                keep.push(("page", n.to_string()));
            }
            links.kb(kb)
        }
        Route::Doc(kb, id, of) => match of {
            DocRoute::Page => {
                if let Some(n) = number("p") {
                    keep.push(("p", n.to_string()));
                }
                links.doc(kb, id)
            }
            DocRoute::Contents => links.contents(kb, id),
            DocRoute::Comments => {
                if let Some(n) = number("s") {
                    keep.push(("s", n.to_string()));
                }
                links.comments(kb, id)
            }
            _ => return None,
        },
        Route::CommentsSeen | Route::Keep => return None,
    };
    if keep.is_empty() {
        return Some(base);
    }
    let mut ser = form_urlencoded::Serializer::new(String::new());
    for (k, v) in &keep {
        ser.append_pair(k, v);
    }
    Some(format!("{base}?{}", ser.finish()))
}

/// Could this be a tag of the index? Tags are short slugs; anything else in
/// `?tag=` is ignored rather than carried from link to link.
fn tag_ok(t: &str) -> bool {
    !t.is_empty() && t.len() <= 64 && !t.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The folder names of a list's documents, as tags spell them.
///
/// A document that declares no tags is stored with the names of its last
/// folders instead (`parser::path_derived_tags`), and the store does not keep
/// which of the two a tag is. A reader page names no filesystem location, so a
/// tag that is also the name of a folder above its document counts as one.
struct FolderNames<'a> {
    /// The corpus root as configured. Tags come from this spelling, while a
    /// row holds the canonical path, which differs behind a symlink.
    root: Vec<String>,
    by_folder: HashMap<&'a str, Vec<String>>,
}

impl<'a> FolderNames<'a> {
    fn new(root: &Path, paths: impl Iterator<Item = &'a str>) -> Self {
        let mut by_folder = HashMap::new();
        for path in paths {
            by_folder
                .entry(folder_of(path))
                .or_insert_with_key(|folder| slugs_of(folder));
        }
        Self {
            root: slugs_of(&root.to_string_lossy()),
            by_folder,
        }
    }

    /// May `tag` of the document at `path` be shown and asked for?
    fn allow(&self, path: &str, tag: &str) -> bool {
        let names = self.by_folder.get(folder_of(path));
        !names
            .into_iter()
            .chain([&self.root])
            .flatten()
            .any(|n| n == tag)
    }
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn slugs_of(folder: &str) -> Vec<String> {
    folder
        .split(['/', '\\'])
        .map(kb_core::parser::slugify_tag)
        .filter(|s| !s.is_empty())
        .collect()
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
    // A POST is only ever one of the forms; a GET is anything but them.
    if is_post != route.is_form() {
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
            // The slash-less home's relative root is the token itself; a
            // `Location` built from it would put the token in a header.
            let bare_home = matches!(route, Route::Home) && !path.ends_with('/');
            let about_comments = matches!(
                route,
                Route::MyComments | Route::Doc(_, _, DocRoute::Comments)
            );
            let in_grant = grant.iter().any(|g| {
                route.kb().is_none_or(|kb| g.name == kb)
                    && (!about_comments || comments_granted(rt, rec, &g.name))
            });
            let target = (!bare_home && in_grant)
                .then(|| clean_url(&route, &links, uri))
                .flatten();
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

    let req = Req {
        state,
        rt,
        rec,
        links: &links,
        root: &root,
        uri,
        headers,
        prefs,
        client: &key,
        now,
        head: method == Method::HEAD,
    };
    let g = route
        .kb()
        .and_then(|kb| grant.iter().find(|g| g.name == kb));
    let resp = match (&route, g) {
        (Route::Home, _) => home_page(&req, &grant).await,
        (Route::SearchAll, _) => search_page(&req, &grant, None).await,
        (Route::MyComments, _) => my_comments_page(&req, &grant).await,
        (Route::CommentsSeen, _) => comments_seen(&req, &grant).await,
        (Route::Keep, _) => keep_list(&req, &grant).await,
        (Route::Kb(_), Some(g)) => list_page(&req, g).await,
        (Route::Search(_), Some(g)) => search_page(&req, std::slice::from_ref(g), Some(g)).await,
        (Route::Doc(_, id, of), Some(g)) => match of {
            DocRoute::Page => doc_page(&req, g, id).await,
            DocRoute::Contents => contents_page(&req, g, id).await,
            DocRoute::Comments => doc_comments_page(&req, g, id).await,
            DocRoute::Keep => keep_doc(&req, g, id).await,
            DocRoute::Turn => turn(&req, g, id, body).await,
            DocRoute::Mark => mark(&req, g, id, body).await,
            DocRoute::Comment => comment_post(&req, g, id, body).await,
            DocRoute::Reply(cid) => reply_post(&req, g, id, cid, body).await,
            DocRoute::Status(cid) => status_post(&req, g, id, cid, body).await,
        },
        (Route::Kb(_) | Route::Search(_) | Route::Doc(..), None) => not_found(),
    };
    // The audit trail: who (token id, never the token), from where, what.
    tracing::info!(
        target: "kb_server::reader",
        token_id = %rec.id,
        client = %key,
        route = route.name(),
        kb = %route.kb().unwrap_or_default(),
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

/// One request past the gate, with everything the pages need.
struct Req<'a> {
    state: &'a Arc<KbHandles>,
    rt: &'a ReaderRuntime,
    rec: &'a TokenRecord,
    links: &'a Links,
    /// The way from the URL being served to the token root.
    root: &'a str,
    uri: &'a Uri,
    headers: &'a HeaderMap,
    prefs: Prefs,
    /// The client, as the log lines name it.
    client: &'a str,
    now: i64,
    /// A HEAD request: nothing is recorded.
    head: bool,
}

impl Req<'_> {
    /// The user whose reading state this link keeps in `g`, if any. THE one
    /// question before anything about reading is shown or stored.
    fn reads_as(&self, g: &Granted<'_>) -> Option<&str> {
        reader_tokens::reading_granted(&self.rt.cfg, self.rec, g.ctx.reading_progress)
    }

    fn may_comment(&self, g: &Granted<'_>) -> bool {
        comments_granted(self.rt, self.rec, &g.name)
    }

    fn me(&self, g: &Granted<'_>) -> rc::Me {
        rc::Me::new(self.rec, self.reads_as(g))
    }
}

/// A store error behind a page: logged once here, never shown.
fn store_failed(g: &Granted<'_>, what: &'static str, e: &kb_core::Error) {
    tracing::warn!(target: "kb_server::reader", kb = %g.name, what, error = %e, "reader store access failed");
}

/// What the link's user has read in one corpus.
struct ReadIn {
    states: HashMap<String, ReadRollup>,
    opened: HashMap<String, i64>,
}

impl ReadIn {
    fn of(&self, d: &DocSummary) -> view::Progress {
        let rollup = self.states.get(&d.id);
        let state = rollup.map_or(ReadState::Unread, |r| r.state);
        let pct = rollup.map_or(0, |r| r.completion_pct);
        view::Progress {
            state,
            pct,
            changed: reading::changed_since(d.mtime_unix, self.opened.get(&d.id).copied()),
            minutes_left: d
                .word_count
                .filter(|_| state == ReadState::InProgress)
                .map(|words| minutes_left(words, pct)),
            page: None,
        }
    }
}

/// Minutes for the part of `words` after `pct`, rounded up, at least one.
fn minutes_left(words: u32, pct: u8) -> u32 {
    let left = i64::from(words) * i64::from(100 - pct.min(100)) / 100;
    let minutes = (reading::expected_ms(left) + 59_999) / 60_000;
    u32::try_from(minutes).unwrap_or(u32::MAX).max(1)
}

/// `None` when the link keeps no reading state in `g`, or when the store
/// cannot be read: a page then says nothing rather than "Unread".
async fn read_in(req: &Req<'_>, g: &Granted<'_>) -> Option<ReadIn> {
    let user = req.reads_as(g)?;
    let storage = &g.ctx.storage;
    let (states, opened) = tokio::join!(
        storage.reading_rollup(user.to_string()),
        storage.reading_last_web_open(user.to_string())
    );
    match (states, opened) {
        (Ok(states), Ok(opened)) => Some(ReadIn { states, opened }),
        (Err(e), _) | (_, Err(e)) => {
            store_failed(g, "reading state", &e);
            None
        }
    }
}

fn entry(g: &Granted<'_>, d: &DocSummary, read: Option<&ReadIn>) -> view::DocEntry {
    let rules = g.ctx.outbound.as_deref();
    view::DocEntry {
        kb: g.name.clone(),
        id: d.id.clone(),
        title: reader_html::redact_text(&d.title, rules),
        mtime: d.mtime_unix,
        summary: d.summary.as_deref().map(|s| shown_excerpt(s, rules)),
        progress: read.map(|r| r.of(d)),
    }
}

fn recency(d: &DocSummary) -> i64 {
    d.mtime_unix.or(d.indexed_at_unix).unwrap_or(0)
}

/// One granted corpus on Home.
struct Shelf<'a> {
    g: &'a Granted<'a>,
    rows: Arc<Vec<DocRow>>,
    read: Option<ReadIn>,
}

impl Shelf<'_> {
    fn docs(&self) -> impl Iterator<Item = &DocSummary> {
        self.rows.iter().map(|r| &r.doc).filter(|d| visible(d))
    }
}

/// A document and the shelf it stands on.
type Pick<'a> = (&'a Shelf<'a>, &'a DocSummary);

async fn open_shelves<'a>(
    req: &Req<'_>,
    grant: &'a [Granted<'a>],
) -> Result<Vec<Shelf<'a>>, Response<Body>> {
    let mut shelves = Vec::with_capacity(grant.len());
    for g in grant {
        let rows = match crate::routes::docs::gallery_snapshot(g.ctx).await {
            Ok((rows, _)) => rows,
            Err(_) => return Err(server_error()),
        };
        let read = read_in(req, g).await;
        shelves.push(Shelf { g, rows, read });
    }
    Ok(shelves)
}

async fn home_page(req: &Req<'_>, grant: &[Granted<'_>]) -> Response<Body> {
    let shelves = match open_shelves(req, grant).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let mut v = view::HomeView::default();
    for s in &shelves {
        let unread = s.read.as_ref().map(|r| {
            s.docs()
                .filter(|d| r.of(d).state == ReadState::Unread)
                .count()
        });
        v.kbs.push(view::KbEntry {
            name: s.g.name.clone(),
            count: s.docs().count(),
            unread,
        });
    }
    if shelves.iter().any(|s| s.read.is_some()) {
        v.reading = Some(view::HomeReading {
            going_on: going_on(req, &shelves).await,
            answers: Vec::new(),
            fresh: fresh(req, &shelves)
                .await
                .into_iter()
                .take(HOME_NEW)
                .map(|(s, d)| entry(s.g, d, s.read.as_ref()))
                .collect(),
        });
    } else {
        v.recent = recent(&shelves)
            .into_iter()
            .take(HOME_RECENT)
            .map(|(s, d)| entry(s.g, d, None))
            .collect();
    }
    if grant.iter().any(|g| req.may_comment(g)) {
        let mine = my_threads(req, grant).await;
        v.my_comments = Some(mine.iter().map(|m| m.new).sum());
        if let Some(r) = &mut v.reading {
            r.answers = mine
                .into_iter()
                .filter_map(|m| {
                    let (who, date) = m.answer?;
                    Some(view::AnswerEntry {
                        kb: m.kb,
                        id: m.id,
                        comment_id: m.card.id,
                        about: m.about,
                        who,
                        date,
                    })
                })
                .take(HOME_NEW)
                .collect();
        }
    }
    page(view::render_home(req.links, req.prefs, &v))
}

/// Every document, the newest first.
fn recent<'a>(shelves: &'a [Shelf<'a>]) -> Vec<Pick<'a>> {
    let mut pool: Vec<Pick<'a>> = Vec::new();
    for s in shelves {
        pool.extend(s.docs().map(|d| (s, d)));
    }
    pool.sort_by(|(_, a), (_, b)| recency(b).cmp(&recency(a)).then_with(|| a.id.cmp(&b.id)));
    pool
}

/// Begun and not finished, the last one opened first.
fn begun<'a>(shelves: &'a [Shelf<'a>]) -> Vec<Pick<'a>> {
    let mut begun: Vec<(i64, &'a Shelf<'a>, &'a DocSummary)> = Vec::new();
    for s in shelves {
        let Some(read) = &s.read else { continue };
        for d in s.docs() {
            let Some(r) = read.states.get(&d.id) else {
                continue;
            };
            if r.state == ReadState::InProgress && r.completion_pct > 0 {
                begun.push((r.last_opened_unix.unwrap_or(0), s, d));
            }
        }
    }
    begun.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.id.cmp(&b.2.id)));
    begun.into_iter().map(|(_, s, d)| (s, d)).collect()
}

/// "Continue reading", with the page of the place.
async fn going_on(req: &Req<'_>, shelves: &[Shelf<'_>]) -> Vec<view::DocEntry> {
    let mut begun = begun(shelves);
    begun.truncate(HOME_GOING_ON);
    let mut out = Vec::with_capacity(begun.len());
    for (s, d) in begun {
        let mut e = entry(s.g, d, s.read.as_ref());
        if let Some(p) = &mut e.progress {
            p.page = place_page(req, s.g, &d.id).await;
        }
        out.push(e);
    }
    out
}

/// `(page, pages)` of the place in a document, both from 1. `None` when the
/// document cannot be shown or has no place yet.
async fn place_page(req: &Req<'_>, g: &Granted<'_>, id: &str) -> Option<(usize, usize)> {
    let place = place_of(req, g, id).await?;
    let pages = load(g, id, DOC_ROOT, req.rt).await.ok()?.pages.ok()?;
    let (page, _) = locate(&pages, &place);
    Some((page + 1, pages.pages.len()))
}

/// "New since your last visit": first indexed after the last reading session
/// ended, in any of the corpora, and not opened yet, the newest first. Empty on
/// a first visit.
async fn fresh<'a>(req: &Req<'_>, shelves: &'a [Shelf<'a>]) -> Vec<Pick<'a>> {
    let mut since: Option<i64> = None;
    for s in shelves {
        let Some(user) = req.reads_as(s.g) else {
            continue;
        };
        match s.g.ctx.storage.reading_last_session(user, req.now).await {
            Ok(t) => since = since.max(t),
            Err(e) => store_failed(s.g, "last session", &e),
        }
    }
    let Some(since) = since else {
        return Vec::new();
    };
    let mut found: Vec<(i64, &'a Shelf<'a>, &'a DocSummary)> = Vec::new();
    for s in shelves {
        let Some(read) = &s.read else { continue };
        // A row is indexed at or after the first time, so this keeps the
        // question to the store small.
        let docs: Vec<&DocSummary> = s
            .docs()
            .filter(|d| d.indexed_at_unix.is_some_and(|t| t > since))
            .filter(|d| read.of(d).state == ReadState::Unread)
            .collect();
        let ids: Vec<String> = docs.iter().map(|d| d.id.clone()).collect();
        let first = match s.g.ctx.storage.first_seen_for_ids(ids).await {
            Ok(m) => m,
            Err(e) => {
                store_failed(s.g, "first indexed", &e);
                continue;
            }
        };
        for d in docs {
            if let Some(t) = first.get(&d.id).filter(|t| **t > since) {
                found.push((*t, s, d));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.id.cmp(&b.2.id)));
    found.into_iter().map(|(_, s, d)| (s, d)).collect()
}

/// `GET /keep`: the documents a device may want without a network, from the
/// same lists as Home. One the reader does not show (too large, for example)
/// is left out.
///
/// The revision and the page of the place need the document in pages. The cost
/// is bounded: at most 15 documents, none over `max_doc_bytes`, [`rk::AT_ONCE`]
/// at a time, and from the page cache once they were rendered.
async fn keep_list(req: &Req<'_>, grant: &[Granted<'_>]) -> Response<Body> {
    let shelves = match open_shelves(req, grant).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    // Without what he has read this would be the list of another link, and the
    // device removes what is not listed.
    if shelves
        .iter()
        .any(|s| s.read.is_none() && req.reads_as(s.g).is_some())
    {
        return server_error();
    }
    let mut picked;
    if shelves.iter().any(|s| s.read.is_some()) {
        picked = begun(&shelves);
        picked.truncate(rk::KEEP_READING);
        picked.extend(fresh(req, &shelves).await.into_iter().take(rk::KEEP_NEW));
    } else {
        picked = recent(&shelves);
        picked.truncate(rk::KEEP_READING);
    }
    let mut docs = Vec::with_capacity(picked.len());
    for some in picked.chunks(rk::AT_ONCE) {
        let mut opening = Vec::with_capacity(some.len());
        for (s, d) in some {
            opening.push(open_to_keep(req, s.g, &d.id));
        }
        for ((s, d), opened) in some.iter().zip(futures::future::join_all(opening).await) {
            let kept = match opened {
                Ok(Some(k)) => k,
                Ok(None) => continue,
                Err(resp) => return resp,
            };
            docs.push(rk::KeepEntry {
                kb: s.g.name.clone(),
                id: d.id.clone(),
                rev: kept.revision(req),
                pages: kept.pages.pages.len(),
                page: kept.opens_at(),
                read: kept.beside.state == Some(ReadState::Read),
                bytes: kept
                    .pages
                    .pages
                    .iter()
                    .map(|p| view::page_bytes(p.html.len()))
                    .sum(),
                title: kept.doc.title,
            });
        }
    }
    json(&rk::KeepList {
        schema: rk::SCHEMA,
        docs,
    })
}

fn query_pair(uri: &Uri, key: &str) -> Option<String> {
    form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

async fn list_page(req: &Req<'_>, g: &Granted<'_>) -> Response<Body> {
    let page_no = query_pair(req.uri, "page")
        .and_then(|p| p.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_PAGE);
    let show = query_pair(req.uri, "show")
        .and_then(|s| Show::parse(&s))
        .unwrap_or_default();
    if show != Show::All && req.reads_as(g).is_none() {
        return not_found();
    }
    let rows = match crate::routes::docs::gallery_snapshot(g.ctx).await {
        Ok((rows, _)) => rows,
        Err(_) => return server_error(),
    };
    let read = read_in(req, g).await;
    if show != Show::All && read.is_none() {
        return server_error();
    }
    // A tag the corpus rules would rewrite is not offered, and asking for it
    // by name must not confirm it either.
    let rules = g.ctx.outbound.as_deref();
    let tag_shown = |t: &str| tag_ok(t) && reader_html::redact_text(t, rules) == t;
    let tag = query_pair(req.uri, "tag").filter(|t| tag_shown(t));
    let mut docs: Vec<&DocSummary> = rows.iter().map(|r| &r.doc).filter(|d| visible(d)).collect();
    // Offered, counted and asked for by one rule: a folder name in `?tag=`
    // finds nothing, like a tag nobody uses.
    let paths = docs.iter().copied().map(|d| d.path.as_str());
    let folders = FolderNames::new(&g.ctx.source_path, paths);
    let mut tags: BTreeMap<&str, usize> = BTreeMap::new();
    for d in &docs {
        for t in d.tags.iter().filter(|t| folders.allow(&d.path, t)) {
            *tags.entry(t).or_insert(0) += 1;
        }
    }
    let mut tags: Vec<(String, usize)> = tags
        .into_iter()
        .filter(|(t, _)| tag_shown(t))
        .map(|(t, n)| (t.to_string(), n))
        .collect();
    tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    tags.truncate(TAGS_OFFERED);
    if let Some(t) = &tag {
        docs.retain(|d| d.tags.contains(t) && folders.allow(&d.path, t));
    }
    if let Some(r) = &read {
        docs.retain(|d| {
            let p = r.of(d);
            match show {
                Show::All => true,
                Show::Unread => p.state == ReadState::Unread,
                Show::Started => p.state == ReadState::InProgress,
                Show::Read => p.state == ReadState::Read,
                Show::Changed => p.changed,
            }
        });
    }
    docs.sort_by(|a, b| {
        recency(b)
            .cmp(&recency(a))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.id.cmp(&b.id))
    });
    let size = req.rt.cfg.page_size.clamp(1, 200);
    let total = docs.len();
    let pages = total.div_ceil(size).max(1);
    let page_no = page_no.min(pages);
    let entries = docs
        .into_iter()
        .skip((page_no - 1) * size)
        .take(size)
        .map(|d| entry(g, d, read.as_ref()))
        .collect();
    page(view::render_list(
        req.links,
        req.prefs,
        &view::ListView {
            kb: g.name.clone(),
            entries,
            page: page_no,
            pages,
            total,
            show: read.is_some().then_some(show),
            tag,
            tags,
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

/// Search `corpora`, one after the other. `one` is the corpus the page is
/// about, `None` for the search over everything the link may read.
async fn search_page(
    req: &Req<'_>,
    corpora: &[Granted<'_>],
    one: Option<&Granted<'_>>,
) -> Response<Body> {
    let q = clean_query(&query_pair(req.uri, "q").unwrap_or_default());
    let limit = if one.is_some() {
        SEARCH_HITS
    } else {
        SEARCH_ALL_HITS
    };
    let mut groups = Vec::new();
    for g in corpora.iter().filter(|_| !q.is_empty()) {
        // ONE kb at a time, keyword mode, straight against that kb's storage:
        // never `routes::search::get`, whose `scope=all` fans out over every
        // kb. The shared floor answers only from text the link may read (a
        // query the corpus rules would rewrite, `probing`, simply has no hits).
        let found = match boundary::search(g.ctx, &q, limit).await {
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
        if found.hits.is_empty() {
            continue;
        }
        let read = read_in(req, g).await;
        groups.push(view::SearchGroup {
            kb: g.name.clone(),
            hits: found
                .hits
                .iter()
                .map(|d| entry(g, d, read.as_ref()))
                .collect(),
        });
    }
    page(view::render_search(
        req.links,
        req.prefs,
        &view::SearchView {
            kb: one.map(|g| g.name.clone()),
            q,
            groups,
            my_comments: corpora.iter().any(|g| req.may_comment(g)).then_some(0),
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

/// A document this link may open.
struct Loaded {
    row: DocSummary,
    title: String,
    /// The pages, or why the document is not shown (a stub page).
    pages: Result<Arc<Pages>, &'static str>,
    /// Short name of this version of the text ([`Names::version`]), which the
    /// forms carry: a page or section number means nothing in another version.
    version: String,
    /// [`Names::look`]; depends on `root` too.
    look: u64,
}

/// Open a document, sanitise it and cut it into pages, from memory when the
/// file has not changed. `root` leads from the URL the pages are shown at to
/// the token root. `Err` is the finished answer.
async fn load(
    g: &Granted<'_>,
    id: &str,
    root: &str,
    rt: &ReaderRuntime,
) -> Result<Loaded, Response<Body>> {
    let ctx = g.ctx;
    let DocFile { row, canon, meta } = resolve_doc(g, id).await?;
    let title = doc_title(&row, ctx.outbound.as_deref());
    let stub = |row: DocSummary, title: String, reason: &'static str| Loaded {
        row,
        title,
        pages: Err(reason),
        version: String::new(),
        look: 0,
    };

    // The size gate runs on the RAW file, before anything parses it.
    if meta.len() > rt.cfg.max_doc_bytes {
        return Ok(stub(
            row,
            title,
            "This document is too large to show on this reader.",
        ));
    }
    let pipeline = ctx.ext_map.pipeline(&canon);
    if pipeline.is_none() {
        return Ok(stub(
            row,
            title,
            "This kind of document cannot be shown on this reader.",
        ));
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key: CacheKey = (
        g.name.clone(),
        row.id.clone(),
        ctx.storage.index_generation(),
        mtime,
        meta.len(),
        root.to_string(),
    );
    let cached = rt
        .page_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key);
    let (pages, names) = match cached {
        Some(hit) => hit,
        None => {
            let Ok(bytes) = tokio::fs::read(&canon).await else {
                return Err(not_found());
            };
            let Ok(text) = String::from_utf8(bytes) else {
                return Ok(stub(
                    row,
                    title,
                    "This document is not valid text and cannot be shown.",
                ));
            };
            let html = if matches!(pipeline, Some(kb_core::extmap::Pipeline::Markdown)) {
                kb_core::markdown::render_page(&text)
            } else {
                text
            };
            let hrefs = reader_html::relative_hrefs(&html);
            let resolved = resolve_links(ctx, &canon, &hrefs).await;
            let outbound = ctx.outbound.clone();
            let kb = g.name.clone();
            let links = Links::new(root.to_string());
            let rendered = tokio::task::spawn_blocking(move || {
                let doc_href = |id: &str| links.doc(&kb, id);
                reader_html::render_document(
                    &html,
                    &RenderCtx {
                        rules: outbound.as_deref(),
                        resolved: &resolved,
                        doc_href: &doc_href,
                        max_data_image_bytes: reader_html::DEFAULT_MAX_DATA_IMAGE_BYTES,
                        print_external_urls: true,
                    },
                )
                .map(|body| {
                    let pages = reader_pages::paginate(&body);
                    let names = rk::names_of(&pages);
                    (Arc::new(pages), names)
                })
            })
            .await;
            let (pages, names) = match rendered {
                Ok(Ok(r)) => r,
                // A strip or rewrite failure is a STUB, never the document.
                Ok(Err(e)) => {
                    tracing::warn!(target: "kb_server::reader", kb = %g.name, doc = %row.id, error = %e, "reader could not render a document: showing a stub");
                    return Ok(stub(
                        row,
                        title,
                        "This document cannot be shown on this reader.",
                    ));
                }
                Err(_) => return Err(server_error()),
            };
            rt.page_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, Arc::clone(&pages), names);
            (pages, names)
        }
    };
    Ok(Loaded {
        row,
        title,
        pages: Ok(pages),
        version: format!("{:08x}", names.version),
        look: names.look,
    })
}

/// Where the link's user is in a document. `None` without the reading grant,
/// before the first move, and when the store cannot be read.
async fn place_of(req: &Req<'_>, g: &Granted<'_>, id: &str) -> Option<ReadingPlace> {
    let user = req.reads_as(g)?;
    match g.ctx.storage.reading_place(id, user).await {
        Ok(p) => p.map(ReadingPlace::visible).filter(ReadingPlace::started),
        Err(e) => {
            store_failed(g, "place", &e);
            None
        }
    }
}

/// The page of a place (from 0), and the heading to go to when it is on that
/// page but not at its top: the website keeps the place by heading, not by
/// page.
fn locate(pages: &Pages, place: &ReadingPlace) -> (usize, Option<String>) {
    let live_id = place.section_id.as_deref();
    let page = pages.page_of_place(live_id, place.pct);
    let anchor = pages
        .sections
        .iter()
        .position(|s| live_id.is_some() && s.live_id.as_deref() == live_id)
        .filter(|i| pages.sections[*i].page == page)
        .filter(|i| pages.pages[page].first_section != Some(*i))
        .map(reader_pages::section_anchor);
    (page, anchor)
}

/// Where a document opens when no page is asked for: at the place, but a
/// finished one at its start. Finished is what the web app takes for it (read,
/// and the place at the end or at the last heading), or read with the place on
/// the last page, which has no Finished button in a document already read.
fn opens_at(pages: &Pages, place: &ReadingPlace, state: ReadState) -> (usize, Option<String>) {
    let (page, anchor) = locate(pages, place);
    let at_last_heading = pages
        .sections
        .last()
        .is_some_and(|s| s.page == page && s.live_id.is_some() && s.live_id == place.section_id);
    let at_end =
        place.pct >= reading::FULLY_READ_PCT || page + 1 == pages.pages.len() || at_last_heading;
    if state == ReadState::Read && at_end {
        (0, None)
    } else {
        (page, anchor)
    }
}

/// The read state of one document; `None` without the reading grant.
async fn read_state(
    req: &Req<'_>,
    g: &Granted<'_>,
    id: &str,
) -> Result<Option<ReadState>, Response<Body>> {
    let Some(user) = req.reads_as(g) else {
        return Ok(None);
    };
    let ids = vec![id.to_string()];
    match g
        .ctx
        .storage
        .reading_rollup_for_ids(ids, user.to_string())
        .await
    {
        Ok(m) => Ok(Some(m.get(id).map_or(ReadState::Unread, |r| r.state))),
        Err(e) => {
            store_failed(g, "reading state", &e);
            Err(server_error())
        }
    }
}

/// The sections with text on a page (from 0), in the order of the document.
fn sections_on(pages: &Pages, page: usize) -> Vec<usize> {
    let running = pages.pages[page]
        .first_section
        .filter(|i| pages.sections[*i].page != page);
    let starting = pages
        .sections
        .iter()
        .enumerate()
        .filter(|(_, s)| s.page == page)
        .map(|(i, _)| i);
    running.into_iter().chain(starting).collect()
}

/// `303` to a page of a document (from 1), with an optional `#anchor`.
fn to_page(links: &Links, g: &Granted<'_>, id: &str, page: usize, anchor: &str) -> Response<Body> {
    let mut loc = links.doc_page(&g.name, id, page);
    if !anchor.is_empty() {
        loc.push('#');
        loc.push_str(anchor);
    }
    see_other(&loc, None).unwrap_or_else(server_error)
}

/// The public comments of a document; an unreadable file is logged and `Err`.
fn load_comments(req: &Req<'_>, g: &Granted<'_>, id: &str) -> Result<ReviewFile, ()> {
    let path = req.state.paths.kb_review_file(&g.ctx.kb_name, id);
    match review::load(&path) {
        Ok(Some(f)) => Ok(f),
        Ok(None) => Ok(ReviewFile::empty_skeleton(&g.ctx.kb_name, id, "")),
        Err(e) => {
            tracing::warn!(target: "kb_server::reader", kb = %g.name, doc = %id, error = %e, "reader could not load comments");
            Err(())
        }
    }
}

/// What the pages of a document show beside its text.
struct Beside {
    place: Option<ReadingPlace>,
    /// `None` without the reading grant.
    state: Option<ReadState>,
    /// The file is newer than the last visit.
    changed: bool,
    /// Open comments per section and in all; `None` without the comments
    /// grant.
    comments: Option<(HashMap<usize, usize>, usize)>,
}

/// Read what is still missing of [`Beside`]. Records nothing.
async fn beside(
    req: &Req<'_>,
    g: &Granted<'_>,
    doc: &Loaded,
    pages: &Pages,
    place: Option<ReadingPlace>,
    state: Option<ReadState>,
) -> Result<Beside, Response<Body>> {
    let id = doc.row.id.as_str();
    let mut changed = false;
    if let Some(user) = req.reads_as(g) {
        // The newest open so far: the same question the lists ask for
        // "changed".
        match g
            .ctx
            .storage
            .history_web_visits(id.to_string(), user.to_string(), 1)
            .await
        {
            Ok(visits) => {
                changed = reading::changed_since(
                    doc.row.mtime_unix,
                    visits.first().map(|v| v.started_at),
                );
            }
            Err(e) => {
                store_failed(g, "last visit", &e);
                return Err(server_error());
            }
        }
    }
    let comments = req.may_comment(g).then(|| {
        load_comments(req, g, id)
            .map(|f| rc::open_counts(&f, pages))
            .unwrap_or_default()
    });
    Ok(Beside {
        place,
        state,
        changed,
        comments,
    })
}

/// Page `n` (from 0) of a document, as it is shown now. Records nothing.
fn page_html(
    req: &Req<'_>,
    g: &Granted<'_>,
    doc: &Loaded,
    pages: &Pages,
    b: &Beside,
    n: usize,
    notice: Option<String>,
) -> String {
    let id = doc.row.id.as_str();
    let shown = &pages.pages[n];
    let mut body_html = Cow::Borrowed(shown.html.as_str());
    if let Some((per_section, _)) = b.comments.as_ref().filter(|_| !req.prefs.article) {
        // A section that goes on over the page can be commented on at the
        // foot of this one too.
        let mut marks = shown.marks.clone();
        if let Some(i) = sections_on(pages, n).last() {
            if !shown.ends.contains(i) {
                marks.push((shown.html.len(), *i));
            }
        }
        body_html = Cow::Owned(view::with_comment_lines(
            req.links,
            &g.name,
            id,
            &shown.html,
            &marks,
            per_section,
        ));
    }
    view::render_doc(
        req.links,
        req.prefs,
        &view::DocView {
            kb: g.name.clone(),
            id: id.to_string(),
            title: doc.title.clone(),
            mtime: doc.row.mtime_unix,
            body_html: body_html.into_owned(),
            page: n + 1,
            pages: pages.pages.len(),
            pct: if n == 0 { 0 } else { pages.pct_after(n - 1) },
            contents: !pages.sections.is_empty(),
            reading: b.state.map(|state| view::DocReading {
                state,
                changed: b.changed,
                furthest: b
                    .place
                    .as_ref()
                    .map(|p| pages.page_at_pct(p.max_pct))
                    .filter(|far| *far > n)
                    .map(|far| far + 1),
                version: doc.version.clone(),
            }),
            comments: b.comments.as_ref().map(|(_, open)| *open),
            notice,
        },
    )
}

/// `GET .../d/<id>`: one page of the document. Without `?p` it opens where
/// [`opens_at`] says, when there is a place.
async fn doc_page(req: &Req<'_>, g: &Granted<'_>, id: &str) -> Response<Body> {
    let doc = match load(g, id, req.root, req.rt).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let id = doc.row.id.as_str();
    let pages = match &doc.pages {
        Ok(p) => p,
        Err(reason) => {
            return page(view::render_doc_stub(
                req.links, req.prefs, &g.name, id, &doc.title, reason,
            ))
        }
    };
    // A link from another document names a heading, not a page. `find` knows
    // only the ids the page may show, so guessing a withheld one is answered
    // like any unknown id.
    if let Some(h) = query_pair(req.uri, "h") {
        return match pages.find(&h) {
            Some((n, anchor)) => to_page(req.links, g, id, n + 1, &anchor),
            None => to_page(req.links, g, id, 1, ""),
        };
    }
    let place = place_of(req, g, id).await;
    let state = match read_state(req, g, id).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let asked = query_pair(req.uri, "p").and_then(|p| p.trim().parse::<usize>().ok());
    let count = pages.pages.len();
    let n = match (asked, &place) {
        (Some(p), _) => p.clamp(1, count) - 1,
        (None, Some(place)) => match opens_at(pages, place, state.unwrap_or(ReadState::Unread)) {
            (0, None) => 0,
            (n, anchor) => {
                let anchor = anchor.unwrap_or_default();
                return to_page(req.links, g, id, n + 1, &anchor);
            }
        },
        (None, None) => 0,
    };

    // Before the visit is recorded, or the document never looks changed.
    let beside = match beside(req, g, &doc, pages, place, state).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    if let Some(user) = req.reads_as(g).filter(|_| !req.head) {
        req.rt.note_shown(&req.rec.id, &g.name, id, n);
        // The visit, for "last opened"; a failure never hides the page.
        if let Err(e) = g.ctx.storage.reading_open(id, user, req.now).await {
            store_failed(g, "visit", &e);
        }
    }
    let notice = query_pair(req.uri, "n")
        .filter(|v| v == NOTICE_CHANGED)
        .map(|_| "This document changed since the page was opened. This is your place in the new version.".to_string());
    page(page_html(req, g, &doc, pages, &beside, n, notice))
}

/// A document opened for the keep routes.
struct ToKeep {
    doc: Loaded,
    pages: Arc<Pages>,
    beside: Beside,
}

/// `None` for a document the reader does not show.
async fn open_to_keep(
    req: &Req<'_>,
    g: &Granted<'_>,
    id: &str,
) -> Result<Option<ToKeep>, Response<Body>> {
    let doc = match load(g, id, DOC_ROOT, req.rt).await {
        Ok(d) => d,
        Err(resp) if resp.status() == StatusCode::NOT_FOUND => return Ok(None),
        Err(resp) => return Err(resp),
    };
    let pages = match &doc.pages {
        Ok(p) => Arc::clone(p),
        Err(_) => return Ok(None),
    };
    let place = place_of(req, g, &doc.row.id).await;
    let state = read_state(req, g, &doc.row.id).await?;
    let beside = beside(req, g, &doc, &pages, place, state).await?;
    Ok(Some(ToKeep { doc, pages, beside }))
}

impl ToKeep {
    /// The page the document opens at, from 1.
    fn opens_at(&self) -> usize {
        let state = self.beside.state.unwrap_or(ReadState::Unread);
        let place = self.beside.place.as_ref();
        place.map_or(0, |p| opens_at(&self.pages, p, state).0) + 1
    }

    /// Eight hex digits that change when a kept copy would look different:
    /// with the text, the title, the comments its pages count, the shell of the
    /// page and what this link may do. Not with what has been read, which
    /// moves with every page, and not with the date of the file.
    fn revision(&self, req: &Req<'_>) -> String {
        let mut h = Sha256::new();
        h.update(view::DOC_PAGE_REVISION.to_be_bytes());
        h.update(self.doc.look.to_be_bytes());
        h.update(req.prefs.cookie_value());
        h.update([u8::from(self.beside.state.is_some())]);
        if let Some((per_section, open)) = &self.beside.comments {
            let mut counts: Vec<(usize, usize)> =
                per_section.iter().map(|(s, n)| (*s, *n)).collect();
            counts.sort_unstable();
            counts.push((usize::MAX, *open));
            for (section, n) in counts {
                h.update((section as u64).to_be_bytes());
                h.update((n as u64).to_be_bytes());
            }
        }
        h.update(&self.doc.title);
        format!("{:08x}", rk::first_bytes(h) >> 32)
    }
}

/// `GET .../keep`: the document with all its pages, each as `?p=N` shows it
/// now, and its contents page. Records nothing.
async fn keep_doc(req: &Req<'_>, g: &Granted<'_>, id: &str) -> Response<Body> {
    let kept = match open_to_keep(req, g, id).await {
        Ok(Some(k)) => k,
        Ok(None) => return not_found(),
        Err(resp) => return resp,
    };
    // Both are written for their own URLs, not for this one.
    let at_doc = Links::new(DOC_ROOT.to_string());
    let below_doc = Links::new(format!("../{DOC_ROOT}"));
    let as_page = Req {
        links: &at_doc,
        root: DOC_ROOT,
        ..*req
    };
    let ToKeep { doc, pages, beside } = &kept;
    let contents = contents_html(&below_doc, req.prefs, g, doc, pages, beside.place.as_ref());
    let mut size = contents.len();
    let mut html = Vec::with_capacity(pages.pages.len());
    for n in 0..pages.pages.len() {
        let page = page_html(&as_page, g, doc, pages, beside, n, None);
        size += page.len();
        if size > rk::MAX_KEPT_BYTES {
            return too_large_to_keep();
        }
        html.push(page);
    }
    json(&rk::KeptDocument {
        schema: rk::SCHEMA,
        kb: g.name.clone(),
        id: doc.row.id.clone(),
        title: doc.title.clone(),
        rev: kept.revision(req),
        v: doc.version.clone(),
        page: kept.opens_at(),
        contents,
        html,
    })
}

/// The value of `?n=` after a page turn that found another file version.
const NOTICE_CHANGED: &str = "changed";

/// `GET .../contents`: the headings with their pages. Records nothing.
async fn contents_page(req: &Req<'_>, g: &Granted<'_>, id: &str) -> Response<Body> {
    let doc = match load(g, id, DOC_ROOT, req.rt).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let Ok(pages) = &doc.pages else {
        return not_found();
    };
    let place = place_of(req, g, &doc.row.id).await;
    page(contents_html(
        req.links,
        req.prefs,
        g,
        &doc,
        pages,
        place.as_ref(),
    ))
}

fn contents_html(
    links: &Links,
    prefs: Prefs,
    g: &Granted<'_>,
    doc: &Loaded,
    pages: &Pages,
    place: Option<&ReadingPlace>,
) -> String {
    let here = place.and_then(|p| p.section_id.as_deref());
    let rows = pages
        .sections
        .iter()
        .enumerate()
        .map(|(i, s)| view::ContentsRow {
            text: s.text.clone(),
            level: s.level,
            page: s.page + 1,
            anchor: reader_pages::section_anchor(i),
            here: here.is_some() && s.live_id.as_deref() == here,
        })
        .collect();
    view::render_contents(
        links,
        prefs,
        &view::ContentsView {
            kb: g.name.clone(),
            id: doc.row.id.clone(),
            title: doc.title.clone(),
            pages: pages.pages.len(),
            rows,
        },
    )
}

/// The part of the gate every form shares, after its grant: where the post
/// comes from, and that it is a form at all. Refused with the uniform 404.
fn form_ok(req: &Req<'_>) -> bool {
    if !rc::post_origin_ok(req.headers, &req.rt.hostname) {
        let olen = req
            .headers
            .get(header::ORIGIN)
            .map(|v| v.as_bytes().len())
            .unwrap_or(0);
        tracing::info!(target: "kb_server::reader", token_id = %req.rec.id, client = %req.client, reason = "origin", origin_len = olen, "reader form refused");
        return false;
    }
    if !rc::is_form_content_type(req.headers) {
        tracing::debug!(target: "kb_server::reader", reason = "content-type", "reader form refused");
        return false;
    }
    true
}

/// Why a form body could not be read.
enum BodyError {
    TooLarge,
    /// It did not arrive in time.
    Late,
}

async fn read_body(req: &Req<'_>, body: Body, max: usize) -> Result<axum::body::Bytes, BodyError> {
    let declared = req
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|n| n > max as u64) {
        return Err(BodyError::TooLarge);
    }
    match tokio::time::timeout(rc::BODY_READ_TIMEOUT, axum::body::to_bytes(body, max)).await {
        Err(_) => Err(BodyError::Late),
        Ok(Err(_)) => Err(BodyError::TooLarge),
        Ok(Ok(b)) => Ok(b),
    }
}

fn request_timeout() -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::REQUEST_TIMEOUT;
    apply_headers(&mut resp);
    resp
}

/// [`read_body`] for a form that carries no text: one that is too large did
/// not come from a page of the reader.
async fn read_small_form(req: &Req<'_>, body: Body) -> Result<axum::body::Bytes, Response<Body>> {
    read_body(req, body, MAX_SMALL_FORM_BYTES)
        .await
        .map_err(|e| match e {
            BodyError::TooLarge => not_found(),
            BodyError::Late => request_timeout(),
        })
}

/// The first answer to a form that was sent before under the same `ref`.
fn answered_before(req: &Req<'_>, late: &Late) -> Option<Response<Body>> {
    let location = req.rt.answered.find(&req.rec.id, late.name.as_deref()?)?;
    see_other(&location, None)
}

/// Remember the answer to a form with a `ref`, before it is sent. Only a form
/// that worked is remembered: a refused one may be sent again.
async fn remember(req: &Req<'_>, late: Late, resp: Response<Body>) -> Response<Body> {
    let location = resp
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if let (Some(name), Some(location)) = (late.name, location) {
        let answered = Arc::clone(&req.rt.answered);
        let (token_id, now) = (req.rec.id.clone(), req.now);
        let write = move || answered.add(&token_id, &name, &location, now);
        if let Err(e) = tokio::task::spawn_blocking(write).await {
            tracing::warn!(target: "kb_server::reader", error = %e, "could not remember an answered reader form");
        }
    }
    resp
}

/// `POST .../turn`: the page `from` has been read; go to the next one, or
/// finish the document. Sending it twice gives the same answer and the same
/// state. One with `at` that was overtaken by something newer adds only to
/// the furthest point.
async fn turn(req: &Req<'_>, g: &Granted<'_>, id: &str, body: Body) -> Response<Body> {
    let Some(user) = req.reads_as(g) else {
        return not_found();
    };
    if !form_ok(req) {
        return not_found();
    }
    let bytes = match read_small_form(req, body).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let late = Late::of(&bytes, req.now);
    if let Some(resp) = answered_before(req, &late) {
        return resp;
    }
    let doc = match load(g, id, DOC_ROOT, req.rt).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let id = doc.row.id.as_str();
    let Ok(pages) = &doc.pages else {
        return not_found();
    };
    let count = pages.pages.len();
    let from = rc::form_value(&bytes, "from")
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n >= 1);
    let Some(from) = from else {
        return not_found();
    };
    if from > count || rc::form_value(&bytes, "v").as_deref() != Some(doc.version.as_str()) {
        // The numbers belong to another version of the file: mark nothing and
        // open this one as a link without `?p` would.
        let state = match read_state(req, g, id).await {
            Ok(s) => s.unwrap_or(ReadState::Unread),
            Err(resp) => return resp,
        };
        let n = match place_of(req, g, id).await {
            Some(p) => opens_at(pages, &p, state).0,
            None => 0,
        };
        let loc = format!(
            "{}&n={NOTICE_CHANGED}",
            req.links.doc_page(&g.name, id, n + 1)
        );
        let resp = see_other(&loc, None).unwrap_or_else(server_error);
        return remember(req, late, resp).await;
    }
    let left = from - 1;
    let page = &pages.pages[left];
    let on_page = sections_on(pages, left);
    let last = from == count;
    // After the last page the person stays where the document ends.
    let next_section = if last {
        on_page.last().copied()
    } else {
        pages.pages[from].first_section
    };
    let turn = ReadingTurn {
        artifact_id: id.to_string(),
        user: user.to_string(),
        section_id: next_section.and_then(|i| pages.sections[i].live_id.clone()),
        pct: if last { 100 } else { pages.pct_after(left) },
        words_done: page.words_before + page.words,
        words_total: pages.words,
        sections: on_page
            .iter()
            .filter_map(|&i| {
                let s = &pages.sections[i];
                Some(TurnSection {
                    section_id: s.live_id.clone()?,
                    idx: i as i64,
                    text: s.text.clone(),
                    level: i64::from(s.level),
                    words: i64::from(s.words),
                    ended: page.ends.contains(&i),
                })
            })
            .collect(),
        // How long a kept page was open is not known.
        page_ms: match late.at {
            Some(_) => 0,
            None => req.rt.shown_for(&req.rec.id, &g.name, id, left),
        },
        now: req.now,
        at: late.at,
    };
    if let Err(e) = g.ctx.storage.reading_turn(turn).await {
        store_failed(g, "page turn", &e);
        return server_error();
    }
    tell_read(g.ctx, id, user);
    let resp = if last {
        to_page(req.links, g, id, count, "kbr-end")
    } else {
        to_page(req.links, g, id, from + 1, "")
    };
    remember(req, late, resp).await
}

/// `POST .../mark`: mark the document as read or as unread by hand. One with
/// `at` gives way to a newer mark.
async fn mark(req: &Req<'_>, g: &Granted<'_>, id: &str, body: Body) -> Response<Body> {
    let Some(user) = req.reads_as(g) else {
        return not_found();
    };
    if !form_ok(req) {
        return not_found();
    }
    let bytes = match read_small_form(req, body).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let to = rc::form_value(&bytes, "to").and_then(|v| v.parse::<ReadMark>().ok());
    let Some(to) = to else {
        return not_found();
    };
    let late = Late::of(&bytes, req.now);
    if let Some(resp) = answered_before(req, &late) {
        return resp;
    }
    let doc = match load(g, id, DOC_ROOT, req.rt).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let id = doc.row.id.as_str();
    let Ok(pages) = &doc.pages else {
        return not_found();
    };
    let storage = &g.ctx.storage;
    let marked = match late.at {
        Some(at) => storage.reading_mark_late(id, user, to, at).await,
        None => storage.reading_mark(id, user, Some(to), req.now).await,
    };
    if let Err(e) = marked {
        store_failed(g, "mark", &e);
        return server_error();
    }
    tell_read(g.ctx, id, user);
    let from = rc::form_value(&bytes, "from")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, pages.pages.len());
    let resp = to_page(req.links, g, id, from, "");
    remember(req, late, resp).await
}

/// Up to when the answers in each document count as seen: the last visit to
/// its comments page here, or to the document on the website. `None` without
/// the reading grant, or when the store cannot be read.
async fn answers_seen(
    req: &Req<'_>,
    g: &Granted<'_>,
    ids: &[String],
) -> Option<HashMap<String, i64>> {
    let user = req.reads_as(g)?;
    let storage = &g.ctx.storage;
    let (places, website) = tokio::join!(
        storage.reading_places(ids, user),
        storage.reading_last_website_open(user.to_string())
    );
    match (places, website) {
        (Ok(places), Ok(website)) => Some(
            ids.iter()
                .map(|id| {
                    let here = places.get(id).map_or(0, |p| p.answers_seen_at);
                    let there = website.get(id).copied().unwrap_or(0);
                    (id.clone(), here.max(there))
                })
                .collect(),
        ),
        (Err(e), _) | (_, Err(e)) => {
            store_failed(g, "answers seen", &e);
            None
        }
    }
}

/// `GET .../comments`: the comments of the document, or of one section
/// (`?s=N`), with the forms. Seen is kept per document, so only the page with
/// all its comments marks the answers as seen.
async fn doc_comments_page(req: &Req<'_>, g: &Granted<'_>, id: &str) -> Response<Body> {
    if !req.may_comment(g) {
        return not_found();
    }
    let doc = match load(g, id, DOC_ROOT, req.rt).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let id = doc.row.id.as_str();
    let Ok(pages) = &doc.pages else {
        return not_found();
    };
    let only = query_pair(req.uri, "s")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
        .filter(|i| *i < pages.sections.len());
    let form = view::FormView {
        section: only.map(|i| form_section(pages, i, &doc.version)),
        ..Default::default()
    };
    let ids = [id.to_string()];
    let seen = answers_seen(req, g, &ids).await;
    let me = req.me(g);
    let saved = [("sent", false), ("replied", true)]
        .into_iter()
        .find_map(|(key, reply)| {
            query_pair(req.uri, key).map(|comment_id| Saved { comment_id, reply })
        });
    let doc_url = req.links.doc(&g.name, id);
    let mut about = only;
    let comments = match load_comments(req, g, id) {
        Ok(file) => {
            if let Some(n) = &saved {
                let public = file.visible(Visibility::Public);
                let c = public.into_iter().find(|c| c.id == n.comment_id);
                about = about.or(c.and_then(|c| rc::section_of(&c.anchor, pages)));
            }
            let ctx = rc::ViewCtx {
                me: &me,
                rules: g.ctx.outbound.as_deref(),
                pages,
                only,
                seen: seen.as_ref().and_then(|m| m.get(id).copied()),
                doc: doc_url,
            };
            rc::build_view(&file, &ctx, saved, form)
        }
        Err(()) => view::CommentsView {
            unavailable: true,
            as_user: me.link_user.clone(),
            doc: doc_url,
            form,
            ..Default::default()
        },
    };
    let back = match about {
        Some(i) => pages.sections[i].page,
        None => match place_of(req, g, id).await {
            Some(p) => locate(pages, &p).0,
            None => 0,
        },
    };
    if let Some(user) = req
        .reads_as(g)
        .filter(|_| only.is_none() && !req.head && !comments.unavailable)
    {
        if let Err(e) = g
            .ctx
            .storage
            .reading_answers_seen(&ids, user, req.now)
            .await
        {
            store_failed(g, "answers seen", &e);
        }
    }
    page(view::render_doc_comments(
        req.links,
        req.prefs,
        &view::DocCommentsView {
            kb: g.name.clone(),
            id: id.to_string(),
            title: doc.title.clone(),
            back: back + 1,
            section_only: only.is_some(),
            comments,
        },
    ))
}

fn form_section(pages: &Pages, i: usize, version: &str) -> view::FormSection {
    view::FormSection {
        number: i + 1,
        text: pages.sections[i].text.clone(),
        version: version.to_string(),
    }
}

/// One of my threads, ready to show.
struct Mine {
    kb: String,
    id: String,
    title: String,
    card: view::CommentView,
    about: String,
    active: i64,
    /// New answers in it, and who wrote the newest one when.
    new: usize,
    answer: Option<(String, String)>,
}

/// My threads in every granted corpus that takes comments from this link, in
/// documents the link may open: those with new answers first, then the last
/// active one.
async fn my_threads(req: &Req<'_>, grant: &[Granted<'_>]) -> Vec<Mine> {
    let mut out = Vec::new();
    for g in grant.iter().filter(|g| req.may_comment(g)) {
        let me = req.me(g);
        let dir = req.state.paths.kb_review_dir(&g.ctx.kb_name);
        let mine = me.clone();
        let threads = tokio::task::spawn_blocking(move || rc::my_threads(&dir, &mine))
            .await
            .unwrap_or_default();
        if threads.is_empty() {
            continue;
        }
        let ids: BTreeSet<String> = threads.iter().map(|t| t.artifact_id.clone()).collect();
        let rows = match crate::routes::docs::gallery_snapshot(g.ctx).await {
            Ok((rows, _)) => rows,
            Err(e) => {
                store_failed(g, "documents", &e);
                continue;
            }
        };
        let docs: HashMap<&str, &DocSummary> = rows
            .iter()
            .map(|r| &r.doc)
            .filter(|d| visible(d) && ids.contains(&d.id))
            .map(|d| (d.id.as_str(), d))
            .collect();
        let ids: Vec<String> = ids.into_iter().collect();
        let seen = answers_seen(req, g, &ids).await;
        let rules = g.ctx.outbound.as_deref();
        for t in &threads {
            let Some(d) = docs.get(t.artifact_id.as_str()) else {
                continue;
            };
            let seen = seen.as_ref().and_then(|m| m.get(&t.artifact_id).copied());
            let (newest, new) = match seen {
                Some(s) => rc::new_answers(&t.comment, &me, s),
                None => (None, 0),
            };
            out.push(Mine {
                kb: g.name.clone(),
                id: t.artifact_id.clone(),
                title: doc_title(d, rules),
                card: rc::comment_view(&t.comment, &me, rules, None, seen),
                about: rc::about(&t.comment, rules),
                active: rc::last_activity(&t.comment),
                new,
                answer: newest.map(|r| {
                    let who = rc::who_label(r.user.as_deref(), r.author, &me);
                    (who, rc::day(r.created_at))
                }),
            });
        }
    }
    out.sort_by(|a, b| {
        (b.new > 0, b.active)
            .cmp(&(a.new > 0, a.active))
            .then_with(|| a.card.id.cmp(&b.card.id))
    });
    out
}

/// `GET /comments`: every thread I take part in.
async fn my_comments_page(req: &Req<'_>, grant: &[Granted<'_>]) -> Response<Body> {
    if !grant.iter().any(|g| req.may_comment(g)) {
        return not_found();
    }
    let keeps_seen = grant
        .iter()
        .any(|g| req.may_comment(g) && req.reads_as(g).is_some());
    let mut mine = my_threads(req, grant).await;
    let new: usize = mine.iter().map(|m| m.new).sum();
    let more = mine.len().saturating_sub(MAX_MINE);
    mine.truncate(MAX_MINE);
    page(view::render_my_comments(
        req.links,
        req.prefs,
        &view::MineView {
            entries: mine
                .into_iter()
                .map(|m| view::MineEntry {
                    kb: m.kb,
                    id: m.id,
                    title: m.title,
                    card: m.card,
                })
                .collect(),
            new: keeps_seen.then_some(new),
            more,
        },
    ))
}

/// `POST /comments/seen`: every answer up to now has been seen.
async fn comments_seen(req: &Req<'_>, grant: &[Granted<'_>]) -> Response<Body> {
    let granted: Vec<(&Granted<'_>, &str)> = grant
        .iter()
        .filter(|g| req.may_comment(g))
        .filter_map(|g| Some((g, req.reads_as(g)?)))
        .collect();
    if granted.is_empty() || !form_ok(req) {
        return not_found();
    }
    let mine = my_threads(req, grant).await;
    for (g, user) in granted {
        let ids: BTreeSet<String> = mine
            .iter()
            .filter(|m| m.kb == g.name && m.new > 0)
            .map(|m| m.id.clone())
            .collect();
        if ids.is_empty() {
            continue;
        }
        let ids: Vec<String> = ids.into_iter().collect();
        if let Err(e) = g
            .ctx
            .storage
            .reading_answers_seen(&ids, user, req.now)
            .await
        {
            store_failed(g, "answers seen", &e);
            return server_error();
        }
    }
    see_other(&req.links.my_comments(), None).unwrap_or_else(server_error)
}

/// The page for a refused comment or reply, only ever sent to a granted token.
struct Refusal<'a> {
    req: &'a Req<'a>,
    g: &'a Granted<'a>,
    doc: &'a Loaded,
    as_user: &'a str,
}

impl Refusal<'_> {
    fn answer(
        &self,
        status: StatusCode,
        message: String,
        form: Option<view::RefusedForm>,
    ) -> Response<Body> {
        page_status(
            status,
            view::render_comment_error(
                self.req.links,
                self.req.prefs,
                &view::CommentErrorView {
                    kb: self.g.name.clone(),
                    id: self.doc.row.id.clone(),
                    title: self.doc.title.clone(),
                    message,
                    as_user: self.as_user.to_string(),
                    form,
                },
            ),
        )
    }

    /// The body could not be read. The text is lost, so there is no form.
    fn unread_body(&self, e: BodyError) -> Response<Body> {
        match e {
            BodyError::Late => request_timeout(),
            BodyError::TooLarge => self.answer(
                StatusCode::PAYLOAD_TOO_LARGE,
                "That comment is too large to send.".to_string(),
                None,
            ),
        }
    }

    fn over_budget(&self, retry: u64, form: view::RefusedForm) -> Response<Body> {
        let minutes = retry.div_ceil(60).max(1);
        let mut resp = self.answer(
            StatusCode::TOO_MANY_REQUESTS,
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

    fn not_saved(&self, form: view::RefusedForm) -> Response<Body> {
        self.answer(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The comment could not be saved. Your text is still in the form below: try sending it again."
                .to_string(),
            Some(form),
        )
    }
}

/// `303` to a comment on the comments page, with the notice `key` names.
fn to_comment(
    req: &Req<'_>,
    g: &Granted<'_>,
    id: &str,
    key: Option<&str>,
    comment_id: &str,
) -> Response<Body> {
    let page = req.links.comments(&g.name, id);
    let notice = key
        .map(|k| format!("?{k}={comment_id}"))
        .unwrap_or_default();
    let loc = format!("{page}{notice}#kbr-c-{comment_id}");
    see_other(&loc, None).unwrap_or_else(server_error)
}

/// `POST .../d/<id>/comment`: the grant, then the rest of the gate in order
/// (origin, content type, document, body), then the write. Steps that precede
/// the body refuse with the uniform 404. Commenting is never wider than
/// showing: a document the page would replace with a stub takes no comment.
async fn comment_post(req: &Req<'_>, g: &Granted<'_>, id: &str, body: Body) -> Response<Body> {
    if !req.may_comment(g) || !form_ok(req) {
        return not_found();
    }
    let doc = match load(g, id, DOC_ROOT, req.rt).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let id = doc.row.id.as_str();
    let Ok(pages) = &doc.pages else {
        return not_found();
    };
    let me = req.me(g);
    let refusal = Refusal {
        req,
        g,
        doc: &doc,
        as_user: &me.link_user,
    };
    let bytes = match read_body(req, body, rc::MAX_FORM_BYTES).await {
        Ok(b) => b,
        Err(e) => return refusal.unread_body(e),
    };
    let late = Late::of(&bytes, req.now);
    if let Some(resp) = answered_before(req, &late) {
        return resp;
    }
    // The section is a number in one version of the file. In any other version
    // it may be another heading, so it is not guessed.
    let named = rc::form_value(&bytes, "s");
    let section = named
        .as_deref()
        .and_then(|s| s.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
        .filter(|i| *i < pages.sections.len())
        .filter(|_| rc::form_value(&bytes, "v").as_deref() == Some(doc.version.as_str()));
    let (sub, problem) = rc::parse_form(&bytes);
    let form = view::RefusedForm::Comment(view::FormView {
        text: sub.text.clone(),
        quote: sub.quote.clone(),
        section: section.map(|i| form_section(pages, i, &doc.version)),
    });
    if let Some(message) = problem {
        return refusal.answer(StatusCode::UNPROCESSABLE_ENTITY, message, Some(form));
    }
    // A form that a device kept (`ref`) has nobody who could send it again: its
    // comment goes on the whole document at once.
    if named.is_some() && section.is_none() && late.name.is_none() {
        return refusal.answer(
            StatusCode::CONFLICT,
            "This document changed while you were writing. Send the comment again to add it to the whole document."
                .to_string(),
            Some(form),
        );
    }
    let chars = sub.text.chars().count();
    let draft = rc::Draft {
        anchor: section
            .and_then(|i| rc::section_anchor(pages, i))
            .unwrap_or(Anchor::File),
        body: rc::compose_body(&sub.text, &sub.quote),
        written: late.written(),
    };
    let outcome = rc::save(req.state, g.ctx, id, &doc.row.title, req.rec, draft, || {
        req.rt.comment_limiter.consume(&req.rec.id)
    })
    .await;
    let resp = match outcome {
        rc::SaveOutcome::Created(cid) => {
            tracing::info!(target: "kb_server::reader", token_id = %req.rec.id, client = %req.client, kb = %g.name, doc = %id, comment_id = %cid, chars, "reader comment added");
            to_comment(req, g, id, Some("sent"), &cid)
        }
        rc::SaveOutcome::Duplicate(cid) => {
            tracing::info!(target: "kb_server::reader", token_id = %req.rec.id, client = %req.client, kb = %g.name, doc = %id, comment_id = %cid, duplicate = true, "reader comment repeated");
            to_comment(req, g, id, Some("sent"), &cid)
        }
        rc::SaveOutcome::Capped => refusal.answer(
            StatusCode::CONFLICT,
            format!(
                "This document already has {} open comments from reader links. Some need to be resolved before more can be added.",
                rc::MAX_OPEN_READER_COMMENTS_PER_DOC
            ),
            Some(form),
        ),
        rc::SaveOutcome::Budget(retry) => refusal.over_budget(retry, form),
        rc::SaveOutcome::Failed => refusal.not_saved(form),
    };
    remember(req, late, resp).await
}

/// `POST .../comment/<cid>/reply`: answer a public comment, with the gate of
/// [`comment_post`]. An unknown or private comment is the uniform 404.
async fn reply_post(
    req: &Req<'_>,
    g: &Granted<'_>,
    id: &str,
    cid: &str,
    body: Body,
) -> Response<Body> {
    if !req.may_comment(g) || !form_ok(req) {
        return not_found();
    }
    let doc = match load(g, id, DOC_ROOT, req.rt).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let id = doc.row.id.as_str();
    if doc.pages.is_err() {
        return not_found();
    }
    let me = req.me(g);
    let refusal = Refusal {
        req,
        g,
        doc: &doc,
        as_user: &me.link_user,
    };
    let bytes = match read_body(req, body, rc::MAX_FORM_BYTES).await {
        Ok(b) => b,
        Err(e) => return refusal.unread_body(e),
    };
    let late = Late::of(&bytes, req.now);
    if let Some(resp) = answered_before(req, &late) {
        return resp;
    }
    let (sub, problem) = rc::parse_form(&bytes);
    let form = view::RefusedForm::Reply {
        comment_id: cid.to_string(),
        text: sub.text.clone(),
    };
    if let Some(message) = problem {
        return refusal.answer(StatusCode::UNPROCESSABLE_ENTITY, message, Some(form));
    }
    let chars = sub.text.chars().count();
    let kb: &KbName = &g.ctx.kb_name;
    let draft = rc::ReplyDraft {
        body: rc::compose_body(&sub.text, ""),
        written: late.written(),
    };
    let outcome = rc::reply(req.state, kb, id, cid, &me, draft, || {
        req.rt.comment_limiter.consume(&req.rec.id)
    })
    .await;
    let resp = match outcome {
        rc::ThreadOutcome::Done => {
            tracing::info!(target: "kb_server::reader", token_id = %req.rec.id, client = %req.client, kb = %g.name, doc = %id, comment_id = %cid, chars, "reader reply added");
            to_comment(req, g, id, Some("replied"), cid)
        }
        rc::ThreadOutcome::Missing => not_found(),
        rc::ThreadOutcome::Capped => refusal.answer(
            StatusCode::CONFLICT,
            format!(
                "This comment already has {} replies from reader links.",
                rc::MAX_READER_REPLIES_PER_COMMENT
            ),
            Some(form),
        ),
        rc::ThreadOutcome::Budget(retry) => refusal.over_budget(retry, form),
        rc::ThreadOutcome::Failed => refusal.not_saved(form),
    };
    remember(req, late, resp).await
}

/// `POST .../comment/<cid>/status`: resolve or reopen my own comment.
/// Anybody else's is the uniform 404, like one that does not exist.
async fn status_post(
    req: &Req<'_>,
    g: &Granted<'_>,
    id: &str,
    cid: &str,
    body: Body,
) -> Response<Body> {
    if !req.may_comment(g) || !form_ok(req) {
        return not_found();
    }
    let bytes = match read_small_form(req, body).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let status = match rc::form_value(&bytes, "to").as_deref() {
        Some("resolved") => CommentStatus::Resolved,
        Some("open") => CommentStatus::Open,
        _ => return not_found(),
    };
    let doc = match resolve_doc(g, id).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let id = doc.row.id.as_str();
    let me = req.me(g);
    match rc::set_own_status(req.state, &g.ctx.kb_name, id, cid, &me, status).await {
        rc::ThreadOutcome::Done => {
            tracing::info!(target: "kb_server::reader", token_id = %req.rec.id, client = %req.client, kb = %g.name, doc = %id, comment_id = %cid, ?status, "reader comment status set");
            to_comment(req, g, id, None, cid)
        }
        rc::ThreadOutcome::Failed => server_error(),
        _ => not_found(),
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

    fn pages_of(html: &str) -> Arc<Pages> {
        let ctx = RenderCtx {
            rules: None,
            resolved: &HashMap::new(),
            doc_href: &|id: &str| id.to_string(),
            max_data_image_bytes: 0,
            print_external_urls: true,
        };
        let body = reader_html::render_document(html, &ctx).expect("renders");
        Arc::new(reader_pages::paginate(&body))
    }

    /// Three h2 sections `a`, `b`, `c`: `a` and `b` share the first page,
    /// `c` runs over the next ones.
    fn three_sections() -> Arc<Pages> {
        let words = |n: usize| format!("<p>{}</p>", "word ".repeat(n));
        let long: String = (0..12).map(|_| words(100)).collect();
        pages_of(&format!(
            "<h2 id=\"a\">A</h2>{}<h2 id=\"b\">B</h2>{}<h2 id=\"c\">C</h2>{long}",
            words(100),
            words(200)
        ))
    }

    fn place(section: Option<&str>, pct: u8) -> ReadingPlace {
        ReadingPlace {
            section_id: section.map(str::to_string),
            pct,
            max_pct: pct,
            ..Default::default()
        }
    }

    #[test]
    fn a_place_opens_its_page_and_its_heading_when_that_is_further_down() {
        let p = three_sections();
        assert_eq!(p.sections[1].page, 0, "`b` is on the first page");
        assert_eq!(p.sections[2].page, 1, "`c` starts the second page");
        assert!(p.pages.len() >= 3, "`c` goes on after it");
        assert_eq!(locate(&p, &place(None, 0)), (0, None));
        // Kept by the website: the heading in the middle of a page.
        let at_b = place(Some("b"), 7);
        assert_eq!(
            locate(&p, &at_b),
            (0, Some(reader_pages::section_anchor(1)))
        );
        // A heading at the top of its page needs no jump past the page line.
        assert_eq!(locate(&p, &place(Some("c"), p.pct_after(0))), (1, None));
        // Inside a section of several pages the percentage picks the page.
        assert_eq!(locate(&p, &place(Some("c"), p.pct_after(1))), (2, None));
        // The heading is gone: the percentage alone.
        assert_eq!(locate(&p, &place(Some("gone"), p.pct_after(1))), (2, None));
    }

    #[test]
    fn a_finished_document_opens_at_its_start_and_one_being_read_again_at_the_place() {
        let p = three_sections();
        let last = p.pages.len() - 1;
        let at = |place: &ReadingPlace, state| opens_at(&p, place, state).0;
        let end = place(Some("c"), 100);
        assert_eq!(at(&end, ReadState::Read), 0);
        // Finished on the website: the place stays at the last heading.
        let heading = place(Some("c"), p.pct_after(0));
        assert_eq!(at(&heading, ReadState::Read), 0);
        assert_eq!(at(&heading, ReadState::InProgress), 1);
        // Read again as far as the last page, which has no Finished then.
        let last_page = place(Some("c"), p.pct_after(last - 1));
        assert_eq!(at(&last_page, ReadState::Read), 0);
        assert_eq!(at(&last_page, ReadState::InProgress), last);
        // Marked as read by hand, or being read again: the place stays.
        let middle = place(Some("b"), 7);
        assert_eq!(opens_at(&p, &middle, ReadState::Read), locate(&p, &middle));
    }

    #[test]
    fn a_page_lists_the_section_that_runs_into_it_and_those_that_start_on_it() {
        let p = three_sections();
        assert_eq!(sections_on(&p, 0), [0, 1]);
        assert_eq!(sections_on(&p, 1), [2]);
        assert_eq!(sections_on(&p, 2), [2]);
        // Text before the first heading belongs to no section.
        assert!(sections_on(&pages_of("<p>text</p>"), 0).is_empty());
    }

    fn cache_key(id: &str) -> CacheKey {
        ("k".into(), id.into(), 0, 0, 0, DOC_ROOT.into())
    }

    #[test]
    fn the_page_cache_drops_the_least_recently_read_document_when_it_is_full() {
        let doc = pages_of(&format!("<p>{}</p>", "x".repeat(1000)));
        let one = doc.held_bytes();
        assert!(one >= 1000);
        let names = rk::names_of(&doc);
        let mut c = PageCache::new(2 * one);
        c.insert(cache_key("a"), Arc::clone(&doc), names);
        c.insert(cache_key("b"), Arc::clone(&doc), names);
        assert!(c.get(&cache_key("a")).is_some(), "read again");
        c.insert(cache_key("c"), Arc::clone(&doc), names);
        assert!(c.get(&cache_key("b")).is_none(), "the oldest went");
        assert!(c.get(&cache_key("a")).is_some() && c.get(&cache_key("c")).is_some());
        assert_eq!(c.bytes, 2 * one);
        // Storing the same document again does not count it twice.
        c.insert(cache_key("c"), Arc::clone(&doc), names);
        assert_eq!(c.bytes, 2 * one);
        // A document larger than the whole cache is shown but not kept.
        let huge = pages_of(&format!("<p>{}</p>", "y".repeat(4 * one)));
        c.insert(cache_key("d"), huge, names);
        assert!(c.get(&cache_key("d")).is_none());
        assert!(
            c.get(&cache_key("a")).is_some() && c.get(&cache_key("c")).is_some(),
            "the others stay"
        );
    }

    #[test]
    fn a_tag_that_names_a_folder_above_its_document_is_not_shown() {
        let a = "/mnt/data/my-notes/Team Plans/a.html";
        let b = "/mnt/data/my-notes/b.html";
        // The configured root is a symlink to /mnt/data/my-notes.
        let f = FolderNames::new(Path::new("/home/alice/shelf"), [a, b].into_iter());
        for folder in ["team-plans", "my-notes", "data", "shelf", "alice"] {
            assert!(!f.allow(a, folder), "{folder}");
        }
        assert!(f.allow(a, "ink"));
        // Another document may declare the word that is a folder's name here.
        assert!(f.allow(b, "team-plans"));
    }

    #[test]
    fn minutes_left_are_those_of_the_unread_part_and_never_zero() {
        assert_eq!(minutes_left(2000, 0), 10);
        assert_eq!(minutes_left(2000, 40), 6);
        assert_eq!(minutes_left(2000, 99), 1);
        assert_eq!(minutes_left(0, 0), 1);
        assert_eq!(minutes_left(100, 255), 1);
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
        assert_eq!(parse_tail("/search"), Some(Route::SearchAll));
        assert_eq!(parse_tail("/comments/"), Some(Route::MyComments));
        assert_eq!(parse_tail("/comments/seen"), Some(Route::CommentsSeen));
        assert_eq!(parse_tail("/keep"), Some(Route::Keep));
        let cid = "c_0123456789ab";
        for (tail, of, form) in [
            ("", DocRoute::Page, false),
            ("/contents", DocRoute::Contents, false),
            ("/comments", DocRoute::Comments, false),
            ("/keep", DocRoute::Keep, false),
            ("/turn", DocRoute::Turn, true),
            ("/mark", DocRoute::Mark, true),
            ("/comment", DocRoute::Comment, true),
            (
                "/comment/c_0123456789ab/reply",
                DocRoute::Reply(cid.into()),
                true,
            ),
            (
                "/comment/c_0123456789ab/status",
                DocRoute::Status(cid.into()),
                true,
            ),
        ] {
            let want = Route::Doc("a".into(), "Ab-12".into(), of);
            assert_eq!(want.is_form(), form, "{tail}");
            for slash in ["", "/"] {
                let got = parse_tail(&format!("/k/a/d/Ab-12{tail}{slash}"));
                assert_eq!(got.as_ref(), Some(&want), "{tail}{slash}");
            }
        }
        for bad in [
            "/comments/c_0123456789ab",
            "/search/x",
            "/seen",
            "/keep/x",
            "/k/a/keep",
            "/k/a/d/Ab-12/keep/2",
            "/k/a/comments",
            "/k/a/d/Ab-12/comment/x",
            "/k/a/d/Ab-12/comment/x/reply",
            "/k/a/d/Ab-12/comment/c_0123456789ab",
            "/k/a/d/Ab-12/comment/c_0123456789ab/delete",
            "/k/a/d/Ab-12/comment/c_0123456789ab/reply/x",
            "/k/a/d/Ab-12/turn/2",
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
