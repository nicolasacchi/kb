//! The guest Host's read surface: `/g/v1` identity, search, list and read.
//!
//! `[guest]` is a THIRD trust boundary beside the operator tier and
//! `[reader]` (invariant #4). The Host is diverted before routing by
//! `middleware::guest_boundary`, which hands every request on it to
//! [`serve`]; nothing here is a `.route(`.
//!
//! BEFORE A TOKEN VALIDATES there are exactly two answers, each ONE function:
//! [`guest_runtime::not_found`](crate::guest_runtime::not_found) (the uniform
//! empty 404, for everything outside `/g/v1`) and [`unauthorized`] (the one
//! 401, for everything under it). A third way to build either is a defect
//! even when the bytes match today. Only a WELL-SHAPED token that matches
//! nothing live spends the per-client failure budget, and answers [`throttled`].
//!
//! AFTER IT VALIDATES, every refusal is `application/problem+json` built from
//! `kb_core::guest::render::Problem`, and every answer is written to the
//! access log BEFORE it is sent ([`finish`]): if the row cannot be written the
//! answer is `unavailable` and carries no document byte.
//!
//! No header but `Authorization` is read (the client address comes from
//! `boundary::client_ip`, which applies the trusted-hop rule). No identity is
//! minted. The token never reaches a log line, a span field, an error body, a
//! ledger row or an event: only the 8-hex token id does. The request body is
//! never read.
//!
//! LOCK ORDER. A call takes, in this order and never the reverse:
//!   1. the grant's ASYNC lock (`GuestRuntime::grant_lock`), right after the
//!      rate limit, held until the call's access row is stored;
//!   2. then only leaf std mutexes, each for a short section that never
//!      contains an `.await` and never another lock of this list: `budget`,
//!      `aggregates`, `text_cache`, `grant_throttled`, `budget_rebuilt_at`,
//!      the last-use map (inside `touch`), the `derived` RwLock; and, on
//!      blocking threads only, the acts-ledger and access-log mutexes.
//!
//! No code that holds a std guard waits for the grant lock, and the
//! background tasks and `on_act` never take it (they take leaves only), so
//! the two groups cannot deadlock.
//!
//! The floors are the reader's own, called, not copied: `boundary::{grant,
//! visible, confine, snapshot, match_token}`, `reader::{kb_name_ok,
//! doc_id_ok, resolve_links}` and `reader_html::{render_body, redact_text}`.

use crate::guest_runtime::{CachedText, GuestRuntime, TextEntry, TextKey};
use crate::routes::boundary::{
    self, client_ip, confine, grant, limiter_key, match_token, visible, Granted, TokenMatch,
};
use crate::routes::reader::{doc_id_ok, kb_name_ok, resolve_links};
use crate::state::{KbContext, KbHandles};
use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, HeaderMap, HeaderValue, Method, Request, Response, StatusCode},
};
use kb_core::guest::access::{
    AccessRow, Aggregates, Caps as BudgetCaps, NewAccess, Verb, WINDOW_SECS,
};
use kb_core::guest::acts::{Act, ActKind, Conflict, NewAct, Via};
use kb_core::guest::render::{
    Budget, Caps, Code, CorpusView, DocItem, DropLimits, Hit, Limits, ListView, Manifest,
    OutlineItem, OutlineView, Problem, ReadView, SearchView,
};
use kb_core::guest::text::{self, GuestText, TextCtx};
use kb_core::guest::{clean_field, net_key};
use kb_core::reader_html::{self, RenderCtx};
use kb_core::reader_tokens::{self, TokenRecord};
use kb_core::storage::lance::DocSummary;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::Instrument;

/// The path prefix the surface owns.
const SURFACE: &str = "/g/v1";
/// Documents per list page.
const PAGE_SIZE: usize = 50;
/// Longest search query, in characters.
const MAX_QUERY_CHARS: usize = 200;
/// Search hits: default and ceiling.
const DEFAULT_HITS: usize = 10;
const MAX_HITS: usize = 20;
/// Default read window, bytes.
const DEFAULT_READ_LIMIT: usize = 16_384;
/// A grant makes the daemon rebuild its budget from the log (a scan) at most
/// this often to confirm a trip.
const REBUILD_MIN: Duration = Duration::from_secs(10);
/// How often a budget pause is decided again when another act lands between
/// its decision and its append.
const TRIP_TRIES: usize = 5;
/// How often the token store is diffed against the last snapshot.
const STORE_TICK: Duration = Duration::from_secs(5);
/// How often the access log is fsynced.
const SYNC_TICK: Duration = Duration::from_secs(1);
/// The verbs this unit serves (the drop calls are the next unit's).
const SERVED_VERBS: [&str; 4] = ["identity", "search", "list", "read"];

/// The calls that exist on this surface, from the one verb table: what the
/// self-description lists AND what an `unknown-verb` answer lists.
fn served_verbs() -> Vec<&'static str> {
    kb_core::guest::render::VERBS
        .iter()
        .map(|v| v.name)
        .filter(|n| SERVED_VERBS.contains(n))
        .collect()
}

/// `unknown-verb`, listing only the calls this surface serves.
fn unknown_verb_problem() -> Problem {
    let mut p = Problem::unknown_verb();
    p.verbs = Some(served_verbs());
    p
}

// ---------------------------------------------------------------------------
// The two pre-auth answers
// ---------------------------------------------------------------------------

/// THE answer under `/g/v1` before a token validates: `401`,
/// `WWW-Authenticate: Bearer`, `Cache-Control: no-store`, an empty body,
/// nothing else. One function, no input: it is byte-identical by
/// construction for a missing, malformed, unknown, expired or revoked
/// credential, an unreadable store, and any method or sub-path.
fn unauthorized() -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::UNAUTHORIZED;
    let h = resp.headers_mut();
    h.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// The pre-auth failure budget is spent: `429` with `Retry-After`, empty body.
fn throttled(retry_after: u64) -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::TOO_MANY_REQUESTS;
    let h = resp.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
        h.insert(header::RETRY_AFTER, v);
    }
    resp
}

/// Is `path` under the surface? `/g/v1` and `/g/v1/...`, never `/g/v1x`.
fn under_surface(path: &str) -> bool {
    path == SURFACE
        || path
            .strip_prefix(SURFACE)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The bearer value of the request: exactly ONE `Authorization` header, the
/// `Bearer` scheme (any case), one space, then the value as sent. Anything
/// else is `None` (and so the one 401).
fn bearer_value(headers: &HeaderMap) -> Option<&str> {
    let mut all = headers.get_all(header::AUTHORIZATION).iter();
    let first = all.next()?;
    if all.next().is_some() {
        return None;
    }
    let (scheme, rest) = first.to_str().ok()?.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(rest)
}

/// An operator credential reached the guest Host: the edge in front of it is
/// injecting a bearer. Remember it for the board, and say so once per boot.
/// The value is never logged and the caller's answer is unchanged.
fn note_edge_credential(rt: &GuestRuntime) {
    if !rt.edge_warning.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            target: "kb_server::guest",
            "an operator credential was presented on the guest Host: the edge in front of it is injecting a bearer; it answers 401 and is ignored"
        );
    }
}

// ---------------------------------------------------------------------------
// Entry
// ---------------------------------------------------------------------------

/// Answer one request on the guest Host. Called only by
/// `middleware::guest_boundary`, outside every other layer: no body limit,
/// no timeout, no trace layer has run, so this opens its own span (method and
/// path only: never the query, never a header).
pub(crate) async fn serve(state: &Arc<KbHandles>, req: Request<Body>) -> Response<Body> {
    let Some(rt) = state.guest.runtime() else {
        return crate::guest_runtime::not_found();
    };
    let path = req.uri().path();
    if !under_surface(path) {
        tracing::debug!(target: "kb_server::guest", reason = "path", "guest request outside the surface");
        return crate::guest_runtime::not_found();
    }
    let span = tracing::info_span!(
        target: "kb_server::guest",
        "guest",
        method = %req.method(),
        path = %path
    );
    let (parts, _body) = req.into_parts();
    handle(state, rt, parts).instrument(span).await
}

/// Everything about one request the handlers share.
struct Call<'a> {
    rt: &'a Arc<GuestRuntime>,
    rec: &'a TokenRecord,
    now: i64,
    /// The client's coarse network, for the access row.
    net: String,
    /// The parsed query string (first occurrence of a key wins).
    query: Vec<(String, String)>,
}

impl Call<'_> {
    fn param(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn row(&self, verb: Verb) -> NewAccess {
        NewAccess::new(self.now, &self.rec.id, verb, 200, &self.net)
    }

    fn refuse(&self, row: NewAccess, p: Problem) -> Done {
        Done {
            reply: Reply::problem(&p),
            row,
        }
    }
}

async fn handle(
    state: &Arc<KbHandles>,
    rt: &Arc<GuestRuntime>,
    parts: axum::http::request::Parts,
) -> Response<Body> {
    let peer: Option<IpAddr> = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    let client = client_ip(peer, &parts.headers, &state.origin.trusted_proxies.load());
    let key = limiter_key(client);

    // ---- before a token validates: ONE answer ----
    let Some(presented) = bearer_value(&parts.headers) else {
        tracing::debug!(target: "kb_server::guest", reason = "credential", client = %key, "guest request denied");
        return unauthorized();
    };
    if !reader_tokens::token_shape_ok(&reader_tokens::GUEST, presented) {
        if crate::middleware::is_operator_credential(&state.auth, presented) {
            note_edge_credential(rt);
        }
        tracing::debug!(target: "kb_server::guest", reason = "token-shape", client = %key, "guest request denied");
        return unauthorized();
    }
    let Some(records) = boundary::snapshot(&rt.store).await else {
        tracing::debug!(target: "kb_server::guest", reason = "store-denied", client = %key, "guest request denied");
        return unauthorized();
    };
    let hash = reader_tokens::hash_token(presented);
    let now = chrono::Utc::now().timestamp();
    let rec = match match_token(&records, rt.store.family(), &hash, now) {
        TokenMatch::Live(r) => r,
        other => {
            if let TokenMatch::Dead(r) = other {
                rt.dead_presentations.fetch_add(1, Ordering::Relaxed);
                let why = if r.revoked {
                    "revoked"
                } else if r.created > now {
                    "not-yet-valid"
                } else {
                    "expired"
                };
                // One INFO line per token id per minute: the rest are debug,
                // so refused traffic cannot fill the daemon log.
                if rt.dead_log.allow(&r.id) {
                    tracing::info!(target: "kb_server::guest", token_id = %r.id, client = %key, reason = why, "guest request with a dead token");
                } else {
                    tracing::debug!(target: "kb_server::guest", token_id = %r.id, client = %key, reason = why, "guest request with a dead token");
                }
            }
            rt.failures.fetch_add(1, Ordering::Relaxed);
            if let Err(retry) = rt.fail_limiter.consume(&key) {
                rt.throttled.fetch_add(1, Ordering::Relaxed);
                return throttled(retry);
            }
            tracing::debug!(target: "kb_server::guest", reason = "token", client = %key, "guest request denied");
            return unauthorized();
        }
    };

    // ---- the token validated: one regime ----
    // 1. the per-token budget. No access row: a throttled client must not be
    //    able to flood the log.
    if let Err(retry) = rt.token_limiter.consume(&rec.id) {
        rt.throttled.fetch_add(1, Ordering::Relaxed);
        *rt.grant_throttled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(rec.id.clone())
            .or_insert(0) += 1;
        if rt.throttle_log.allow(&rec.id) {
            tracing::info!(target: "kb_server::guest", token_id = %rec.id, client = %key, status = 429u16, "guest request throttled");
        } else {
            tracing::debug!(target: "kb_server::guest", token_id = %rec.id, client = %key, status = 429u16, "guest request throttled");
        }
        return Reply::problem(&Problem::new(Code::RateLimited, Some(retry))).into_response();
    }

    let call = Call {
        rt,
        rec,
        now,
        net: client.map(net_key).unwrap_or_else(|| "unknown".to_string()),
        query: form_urlencoded::parse(parts.uri.query().unwrap_or("").as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect(),
    };
    let route = parse_route(&parts.method, parts.uri.path());
    let verb = route_verb(&route, &call);

    // The grant's calls are SERIALISED from here (the pause check) to the
    // stored access row: a cap can then be overshot by at most one answer,
    // however many calls arrive at once. See the lock order in the module doc.
    let lock = rt.grant_lock(&rec.id);
    let _serial = lock.lock().await;

    // A call that waited its turn may have waited past a revocation: the
    // liveness decided above is decided again now, against the store as it is.
    // Anything but the same live record is the one 401 (no row, no charge).
    // This takes no lock of its own: `snapshot` reads the store, it does not
    // touch the runtime's mutexes.
    if !still_live(rt, &hash, rec).await {
        return unauthorized();
    }

    // 2. paused: the cached view (this grant, `*`, an unreadable ledger).
    if rt.is_paused(&rec.id) {
        let reply = Reply::problem(&Problem::new(Code::Paused, None));
        return finish(&call, call_done(&call, verb, reply)).await;
    }

    // 3. last-used bookkeeping, best effort.
    if let Some(snapshot) = rt.touch(&rec.id, now) {
        let dir = rt.state_dir().to_path_buf();
        tokio::task::spawn_blocking(move || {
            if let Err(e) = reader_tokens::write_last_used(&reader_tokens::GUEST, &dir, &snapshot) {
                tracing::debug!(target: "kb_server::guest", error = %e, "could not persist guest last-use");
            }
        });
    }

    // 4. route. A call that names no verb of this surface is still a call:
    //    it leaves a row (the board must not say "no calls" while a grant
    //    probes), and the problem lists only the verbs that exist here.
    if route == Route::Unknown {
        return finish(&call, call.refuse(call.row(verb), unknown_verb_problem())).await;
    }
    // Nothing is served that cannot be logged: check before doing the work.
    // (The one other answer without a row; `finish` has the same arm.)
    if rt.access.is_err() {
        return unavailable().into_response();
    }

    // 5. grant.
    let granted = grant(&rec.kbs, &rt.allowed, state);

    // 6. budget, then the call.
    match budget_gate(state, rt, &rec.id, now).await {
        Gate::Serve => {}
        Gate::Paused => {
            let reply = Reply::problem(&Problem::new(Code::Paused, None));
            return finish(&call, call_done(&call, verb, reply)).await;
        }
        Gate::Unavailable => {
            return finish(
                &call,
                call.refuse(call.row(verb), Problem::new(Code::Unavailable, None)),
            )
            .await;
        }
    }
    let done = match route {
        Route::Identity => identity(&call, &granted).await,
        Route::Search => search(&call, &granted).await,
        Route::List => list(&call, &granted).await,
        Route::Read(kb, id) => read(&call, &granted, &kb, &id).await,
        Route::Unknown => call.refuse(call.row(verb), unknown_verb_problem()),
    };
    finish(&call, done).await
}

/// Is `rec` still the live record behind `hash`? Re-reads the token store.
async fn still_live(rt: &GuestRuntime, hash: &str, rec: &TokenRecord) -> bool {
    let Some(records) = boundary::snapshot(&rt.store).await else {
        return false;
    };
    let now = chrono::Utc::now().timestamp();
    matches!(
        match_token(&records, rt.store.family(), hash, now),
        TokenMatch::Live(r) if r.id == rec.id
    )
}

fn unavailable() -> Reply {
    Reply::problem(&Problem::new(Code::Unavailable, None))
}

fn call_done(call: &Call<'_>, verb: Verb, reply: Reply) -> Done {
    Done {
        reply,
        row: call.row(verb),
    }
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

/// What a request under `/g/v1` asks for.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    Identity,
    Search,
    List,
    /// `{kb}` and `{id}` as sent: their SHAPE is checked by the handler, so a
    /// malformed name answers like an absent one.
    Read(String, String),
    Unknown,
}

/// `GET` only: `HEAD` and every other method are an unknown verb.
fn parse_route(method: &Method, path: &str) -> Route {
    if method != Method::GET {
        return Route::Unknown;
    }
    let Some(rest) = path.strip_prefix(SURFACE) else {
        return Route::Unknown;
    };
    match rest {
        "" | "/" => Route::Identity,
        "/search" => Route::Search,
        "/docs" => Route::List,
        _ => {
            let Some(tail) = rest.strip_prefix("/docs/") else {
                return Route::Unknown;
            };
            let mut it = tail.split('/');
            match (it.next(), it.next(), it.next()) {
                (Some(kb), Some(id), None) if !kb.is_empty() && !id.is_empty() => {
                    Route::Read(kb.to_string(), id.to_string())
                }
                _ => Route::Unknown,
            }
        }
    }
}

/// The access-log verb of a route. An unknown one is `Verb::Unknown`: a call
/// and a refusal on the board, never a read.
fn route_verb(route: &Route, call: &Call<'_>) -> Verb {
    match route {
        Route::Identity => Verb::Identity,
        Route::Search => Verb::Search,
        Route::List => Verb::List,
        Route::Read(..) => {
            if call.param("outline") == Some("1") {
                Verb::Outline
            } else {
                Verb::Read
            }
        }
        Route::Unknown => Verb::Unknown,
    }
}

// ---------------------------------------------------------------------------
// Replies and the write-before-respond step
// ---------------------------------------------------------------------------

/// A built answer, held until its access row is written.
struct Reply {
    status: StatusCode,
    content_type: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    /// The problem code, for the access row.
    code: Option<String>,
}

/// An answer and the access row that must be written before it is sent.
/// There is no rowless `Done`: the two answers without a row (`rate-limited`
/// and `unavailable` with the log down) never build one.
struct Done {
    reply: Reply,
    row: NewAccess,
}

impl Reply {
    fn problem(p: &Problem) -> Self {
        let mut headers = Vec::new();
        if let Some(r) = p.retry_after {
            headers.push(("retry-after", r.to_string()));
        }
        Self {
            status: StatusCode::from_u16(p.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            content_type: "application/problem+json",
            headers,
            body: serde_json::to_vec(p).unwrap_or_default(),
            code: Some(p.code.clone()),
        }
    }

    fn json<T: Serialize>(view: &T) -> Self {
        match serde_json::to_vec(view) {
            Ok(body) => Self {
                status: StatusCode::OK,
                content_type: "application/json",
                headers: Vec::new(),
                body,
                code: None,
            },
            Err(_) => unavailable(),
        }
    }

    fn into_response(self) -> Response<Body> {
        let mut resp = Response::new(Body::from(self.body));
        *resp.status_mut() = self.status;
        let h = resp.headers_mut();
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(self.content_type),
        );
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        h.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
        for (name, value) in self.headers {
            if let (Ok(n), Ok(v)) = (
                header::HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(&value),
            ) {
                h.insert(n, v);
            }
        }
        resp
    }
}

/// WRITE BEFORE RESPOND. Append the access row, fold the STORED row into both
/// aggregates, then (and only then) send the answer. If the row cannot be
/// written the answer is `unavailable` and nothing of the original is sent.
/// The append and the fold run in ONE blocking closure: a client that
/// disconnects mid-call cannot leave a row in the log that the aggregates
/// never saw.
async fn finish(call: &Call<'_>, done: Done) -> Response<Body> {
    let Done { reply, mut row } = done;
    let Ok(log) = call.rt.access.as_ref() else {
        return unavailable().into_response();
    };
    row.status = reply.status.as_u16();
    row.bytes_out = reply.body.len() as u64;
    row.code = reply.code.clone();
    let log = Arc::clone(log);
    let rt = Arc::clone(call.rt);
    let stored = tokio::task::spawn_blocking(move || {
        let stored = log.append(row).map_err(|e| e.to_string())?;
        record(&rt, &stored);
        Ok::<AccessRow, String>(stored)
    })
    .await;
    match stored {
        Ok(Ok(stored)) => {
            tracing::info!(
                target: "kb_server::guest",
                token_id = %call.rec.id,
                verb = ?stored.verb,
                status = stored.status,
                bytes_out = stored.bytes_out,
                "guest request"
            );
            reply.into_response()
        }
        Ok(Err(e)) => {
            tracing::warn!(target: "kb_server::guest", token_id = %call.rec.id, error = %e, "guest access row could not be written: answering unavailable");
            unavailable().into_response()
        }
        Err(_) => unavailable().into_response(),
    }
}

/// Fold a STORED row into the board's numbers and the budget's.
fn record(rt: &GuestRuntime, stored: &AccessRow) {
    rt.aggregates
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .record(stored);
    rt.budget
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .record(stored);
}

// ---------------------------------------------------------------------------
// Budgets
// ---------------------------------------------------------------------------

fn budget_caps(rt: &GuestRuntime) -> BudgetCaps {
    BudgetCaps {
        bytes_per_day: rt.cfg.bytes_per_day,
        docs_per_day: u64::from(rt.cfg.docs_per_day),
    }
}

/// What the budget says about one call.
#[derive(Debug, PartialEq, Eq)]
enum Gate {
    Serve,
    /// Over a cap, confirmed (or inside the confirmation interval): answer
    /// `paused`.
    Paused,
    /// Enforcement has nothing to count (never built, or the rebuild failed):
    /// answer `unavailable` rather than serve unmetered.
    Unavailable,
}

/// The budget decision for one call, under the grant's lock. The cached
/// aggregate is only a hint: it can be stale (a human resume, a row another
/// path appended), so a trip is CONFIRMED against a fresh rebuild from the log
/// and the ledger before anything is written (`confirm_trip`).
async fn budget_gate(state: &Arc<KbHandles>, rt: &GuestRuntime, grant: &str, now: i64) -> Gate {
    // Enforcement never runs on an aggregate that was not built. The store
    // ticker retries the rebuild.
    if !rt.budget_built.load(Ordering::Acquire) {
        return Gate::Unavailable;
    }
    let tripped = rt
        .budget
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .over_budget(grant, &budget_caps(rt), now)
        .is_some();
    if !tripped {
        return Gate::Serve;
    }
    let st = Arc::clone(state);
    let g = grant.to_string();
    tokio::task::spawn_blocking(move || confirm_trip(&st, &g, now))
        .await
        .unwrap_or(Gate::Unavailable)
}

/// The cached aggregate says `grant` is over a cap. BLOCKING (scans the log).
///
/// * A grant causes at most one rebuild per [`REBUILD_MIN`]: inside it a
///   tripped grant is answered `paused` without another scan.
/// * `paused { why: budget-* }` is appended only when the REBUILT aggregate
///   still says over and the grant is not already paused, as one
///   compare-and-append on the head read BEFORE the rebuild. One trip writes
///   one act. When any act landed since (another grant's, the ticker's, a
///   human resume the rebuild may not have seen) the whole decision is made
///   again: an unrelated act must not leave the operator without the pause,
///   and a resume must never be overwritten by a stale one.
/// * A rebuild can miss or double-count a row another grant appends while it
///   runs. That is accepted: a trip is always re-checked against a fresh
///   rebuild, and the next rebuild corrects it.
fn confirm_trip(state: &KbHandles, grant: &str, now: i64) -> Gate {
    confirm_trip_with(state, grant, now, &mut |_| {})
}

/// [`confirm_trip`] with a hook called right before each append attempt (a test
/// seam: a unit test appends to the ledger there to move the head).
fn confirm_trip_with(
    state: &KbHandles,
    grant: &str,
    now: i64,
    before_append: &mut dyn FnMut(usize),
) -> Gate {
    let Some(rt) = state.guest.runtime() else {
        return Gate::Unavailable;
    };
    {
        let at = rt
            .budget_rebuilt_at
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((t, ok)) = at.get(grant) {
            if t.elapsed() < REBUILD_MIN {
                // Inside the interval: no second scan. After a rebuild that
                // FAILED nothing was confirmed, so `paused` is not said.
                return if *ok { Gate::Paused } else { Gate::Unavailable };
            }
        }
    }
    for attempt in 0..TRIP_TRIES {
        // ONE view of the ledger, read before the rebuild: an act that lands
        // from here on moves the head and the append below refuses.
        let d = rt.derived();
        let rebuilt = rebuild_budget(rt);
        rt.budget_rebuilt_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(grant.to_string(), (Instant::now(), rebuilt));
        if !rebuilt {
            return Gate::Unavailable;
        }
        let over = rt
            .budget
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .over_budget(grant, &budget_caps(rt), now);
        let Some(why) = over else {
            return Gate::Serve;
        };
        // Already paused (an operator, or an earlier trip): nothing to write.
        if d.is_paused(grant) {
            return Gate::Paused;
        }
        let mut n = NewAct::new(now, ActKind::Paused, "daemon", Via::Daemon);
        n.grant = Some(grant.to_string());
        n.why = Some(why.to_string());
        before_append(attempt);
        match rt.append_act_if(d.head, n) {
            Ok(act) => {
                on_act(state, &act);
                return Gate::Paused;
            }
            Err(Conflict::HeadMoved { .. }) => {}
            Err(e) => {
                tracing::warn!(target: "kb_server::guest", token_id = %grant, conflict = ?e, "a budget pause could not be written: the call is still refused");
                return Gate::Paused;
            }
        }
    }
    // Every try lost its race. Refuse this call, and let the next one decide
    // at once instead of waiting out the interval with no pause on record.
    rt.budget_rebuilt_at
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(grant);
    tracing::warn!(target: "kb_server::guest", token_id = %grant, "a budget pause kept losing its place in the acts ledger: the call is refused and the next one tries again");
    Gate::Paused
}

/// For each NAMED grant, the unix second of its newest honoured `resumed`
/// act. A resume of everything (`*`) is not a budget cut-off: it lifts the
/// global pause only, and must not hand every grant a fresh daily budget. A
/// resume with a field this binary does not know is not honoured, the same
/// rule `pause_state` applies.
fn resume_cutoffs(acts: &[Act]) -> BTreeMap<String, i64> {
    let mut out: BTreeMap<String, i64> = BTreeMap::new();
    for a in acts {
        if a.kind != ActKind::Resumed || !a.extra.is_empty() {
            continue;
        }
        if let Some(g) = a.grant.as_deref().filter(|g| *g != "*") {
            let e = out.entry(g.to_string()).or_insert(a.at);
            *e = (*e).max(a.at);
        }
    }
    out
}

/// The rows budget ENFORCEMENT counts: every row in the window except a
/// grant's rows at or before its own last resume.
fn budget_rows(rows: Vec<AccessRow>, cutoffs: &BTreeMap<String, i64>) -> Vec<AccessRow> {
    rows.into_iter()
        .filter(|r| cutoffs.get(&r.grant).is_none_or(|c| r.at > *c))
        .collect()
}

/// Rebuild the enforcement aggregate from the log, leaving out each resumed
/// grant's rows older than its resume. BLOCKING. `aggregates` (the board's
/// numbers) is never touched. `true` when the aggregate was replaced (and so
/// is built); `false` leaves the previous one in place.
fn rebuild_budget(rt: &GuestRuntime) -> bool {
    let (Ok(log), Ok(acts)) = (rt.access.as_ref(), rt.acts.as_ref()) else {
        return false;
    };
    rt.budget_scans.fetch_add(1, Ordering::Relaxed);
    let now = chrono::Utc::now().timestamp();
    let rows = match log.scan_since(now - WINDOW_SECS) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(target: "kb_server::guest", error = %e, "could not rebuild the guest budget from the access log");
            return false;
        }
    };
    let acts = match acts.read_all() {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!(target: "kb_server::guest", error = %e, "could not read the acts ledger to rebuild the guest budget");
            return false;
        }
    };
    let rows = budget_rows(rows, &resume_cutoffs(&acts));
    *rt.budget.lock().unwrap_or_else(|e| e.into_inner()) = Aggregates::rebuild(&rows, now);
    rt.budget_built.store(true, Ordering::Release);
    true
}

// ---------------------------------------------------------------------------
// guest.updated
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct Updated<'a> {
    seq: u64,
    kind: ActKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    grant: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drop: Option<&'a str>,
}

/// The ONE function called after every SUCCESSFUL acts append (this unit, the
/// drop unit, the operator API): a `resumed` act rebuilds the budget so the
/// grant gets one fresh budget, and `guest.updated` fires once. Never per
/// read. BLOCKING when the act is a resume (it scans the access log): call it
/// from the same `spawn_blocking` as the append.
pub(crate) fn on_act(state: &KbHandles, act: &Act) {
    let Some(rt) = state.guest.runtime() else {
        return;
    };
    if act.kind == ActKind::Resumed {
        // A resume grants ONE fresh budget: rebuild now (not at the next
        // tick), and let the next trip confirm at once instead of waiting
        // out the previous trip's rebuild interval.
        // The stamps go FIRST: a call during the scan must find no stamp
        // from before the resume, or it would be told `paused` on the old
        // aggregate.
        rt.budget_rebuilt_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        rebuild_budget(rt);
    }
    let payload = Updated {
        seq: act.seq,
        kind: act.kind,
        grant: act.grant.as_deref(),
        drop: act.drop.as_deref(),
    };
    if let Ok(v) = serde_json::to_value(&payload) {
        state.bus.emit("guest.updated", v);
    }
}

/// Append an act as the daemon and announce it. `Err` carries a reason that
/// is safe to log.
async fn announce(state: &Arc<KbHandles>, new: NewAct) -> Result<Act, String> {
    let st = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        let rt = st.guest.runtime().ok_or_else(|| "unmounted".to_string())?;
        let act = rt.append_act(new)?;
        on_act(&st, &act);
        Ok(act)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------------------------------------------------------------------------
// Identity
// ---------------------------------------------------------------------------

fn granted_names(grant: &[Granted<'_>]) -> Vec<String> {
    grant.iter().map(|g| g.name.clone()).collect()
}

/// The kb a search / list call names: `kb` is optional only when the grant
/// holds exactly one. A kb outside the grant, a malformed name and a kb that
/// does not exist all answer the SAME `not-in-grant`.
fn pick_kb<'g, 'a>(
    grant: &'g [Granted<'a>],
    param: Option<&str>,
) -> Result<&'g Granted<'a>, Box<Problem>> {
    match param {
        Some(k) => grant
            .iter()
            .find(|g| g.name == k && kb_name_ok(k))
            .ok_or_else(|| Box::new(Problem::not_in_grant(&granted_names(grant)))),
        None if grant.len() == 1 => Ok(&grant[0]),
        None if grant.is_empty() => Err(Box::new(Problem::not_in_grant(&[]))),
        None => Err(Box::new(Problem::new(Code::BadRequest, None))),
    }
}

fn shown(s: &str, rules: Option<&kb_core::scrub::OutboundCache>, max: usize) -> String {
    clean_field(&reader_html::redact_text(s, rules), max)
}

fn recency(d: &DocSummary) -> i64 {
    d.mtime_unix.or(d.indexed_at_unix).unwrap_or(0)
}

fn rel_of(
    d: &DocSummary,
    ctx: &KbContext,
    rules: Option<&kb_core::scrub::OutboundCache>,
) -> String {
    shown(
        &kb_core::paths::doc_rel_path_from_canonical(&d.path, &ctx.source_path),
        rules,
        512,
    )
}

fn title_of(d: &DocSummary, rules: Option<&kb_core::scrub::OutboundCache>) -> String {
    let t = shown(&d.title, rules, 200);
    if t.is_empty() {
        "Untitled".to_string()
    } else {
        t
    }
}

async fn identity(call: &Call<'_>, grant: &[Granted<'_>]) -> Done {
    let rt = call.rt;
    let row = call.row(Verb::Identity);
    let mut corpora = Vec::new();
    for g in grant {
        let rows = match crate::routes::docs::gallery_snapshot(g.ctx).await {
            Ok((rows, _)) => rows,
            Err(_) => return call.refuse(row, Problem::new(Code::Unavailable, None)),
        };
        corpora.push(CorpusView {
            kb: g.name.clone(),
            docs: rows.iter().filter(|r| visible(&r.doc)).count() as u64,
        });
    }
    let used = rt
        .budget
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .stats(&call.rec.id, call.now);
    let caps = budget_caps(rt);
    let cfg = &rt.cfg;
    let limits = Limits {
        rate_per_minute: u64::from(cfg.rate_per_minute),
        max_read_bytes: cfg.max_read_bytes,
        max_doc_bytes: cfg.max_doc_bytes,
        bytes_per_day: Budget {
            cap: caps.bytes_per_day,
            left: caps.bytes_per_day.saturating_sub(used.bytes_out),
        },
        docs_per_day: Budget {
            cap: caps.docs_per_day,
            left: caps.docs_per_day.saturating_sub(used.distinct_docs),
        },
        drops: DropLimits {
            max_bytes: cfg.max_drop_bytes,
            pending: Budget {
                cap: u64::from(cfg.max_pending_drops),
                left: u64::from(cfg.max_pending_drops),
            },
            per_day: Budget {
                cap: u64::from(cfg.drops_per_day),
                left: u64::from(cfg.drops_per_day),
            },
        },
        poll_min_seconds: u64::from(cfg.poll_min_seconds),
    };
    let mut manifest = Manifest::new(
        &call.rec.label,
        &call.rec.id,
        call.rec.expires,
        call.now,
        Caps {
            read: true,
            drop: false,
        },
        corpora,
        limits,
    );
    let served = served_verbs();
    manifest.verbs.retain(|v| served.contains(&v.name.as_str()));
    Done {
        reply: Reply::json(&manifest),
        row,
    }
}

// ---------------------------------------------------------------------------
// Search and list
// ---------------------------------------------------------------------------

fn parse_u64(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

async fn search(call: &Call<'_>, grant: &[Granted<'_>]) -> Done {
    let mut row = call.row(Verb::Search);
    let g = match pick_kb(grant, call.param("kb")) {
        Ok(g) => g,
        Err(p) => return call.refuse(row, *p),
    };
    row.kb = Some(g.name.clone());
    let q = clean_field(call.param("q").unwrap_or(""), MAX_QUERY_CHARS);
    row.q_len = Some(q.chars().count() as u64);
    if q.is_empty() {
        return call.refuse(row, Problem::new(Code::BadRequest, None));
    }
    let limit = match call.param("limit") {
        None => DEFAULT_HITS,
        Some(s) => match parse_u64(s) {
            Some(n) if n >= 1 => usize::try_from(n).unwrap_or(MAX_HITS).min(MAX_HITS),
            _ => return call.refuse(row, Problem::new(Code::BadRequest, None)),
        },
    };
    row.limit = Some(limit as u64);
    // The shared boundary floor decides every hit (a row is returned only when
    // every query term is in its analysed text AFTER the corpus rules ran) and
    // it alone knows whether this query touched withheld text.
    let rules = g.ctx.outbound.as_deref();
    let found = match boundary::search(g.ctx, &q, limit).await {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(target: "kb_server::guest", kb = %g.name, error = %e, "guest search failed");
            return call.refuse(row, Problem::new(Code::Unavailable, None));
        }
    };
    // A query the rules would rewrite (`probing`) or that a candidate matched
    // only through withheld text (`dropped`) is a guess at something withheld:
    // the row keeps its length only, never the text.
    if !found.probing && !found.dropped {
        row.q = Some(q.clone());
    }
    let mut hits = Vec::new();
    let mut ids = Vec::new();
    for d in found.hits.iter() {
        ids.push(d.id.clone());
        hits.push(Hit {
            id: d.id.clone(),
            title: title_of(d, rules),
            rel: rel_of(d, g.ctx, rules),
            snippet: clean_field(
                &crate::routes::reader::shown_excerpt(d.summary.as_deref().unwrap_or(""), rules),
                300,
            ),
        });
    }
    row.hits = Some(hits.len() as u64);
    row.hit_ids = Some(ids);
    Done {
        reply: Reply::json(&SearchView::new(&g.name, hits)),
        row,
    }
}

async fn list(call: &Call<'_>, grant: &[Granted<'_>]) -> Done {
    let mut row = call.row(Verb::List);
    let g = match pick_kb(grant, call.param("kb")) {
        Ok(g) => g,
        Err(p) => return call.refuse(row, *p),
    };
    row.kb = Some(g.name.clone());
    let rows = match crate::routes::docs::gallery_snapshot(g.ctx).await {
        Ok((rows, _)) => rows,
        Err(_) => return call.refuse(row, Problem::new(Code::Unavailable, None)),
    };
    let mut docs: Vec<&DocSummary> = rows.iter().map(|r| &r.doc).filter(|d| visible(d)).collect();
    docs.sort_by(|a, b| {
        recency(b)
            .cmp(&recency(a))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.id.cmp(&b.id))
    });
    let total = docs.len();
    let pages = total.div_ceil(PAGE_SIZE).max(1);
    let page = match call.param("page") {
        None => 1,
        Some(s) => match parse_u64(s) {
            Some(n) if n >= 1 && (n as usize) <= pages => n as usize,
            _ => return call.refuse(row, Problem::new(Code::BadRequest, None)),
        },
    };
    row.offset = Some(((page - 1) * PAGE_SIZE) as u64);
    row.limit = Some(PAGE_SIZE as u64);
    let rules = g.ctx.outbound.as_deref();
    let mut items = Vec::new();
    for d in docs
        .into_iter()
        .skip((page - 1) * PAGE_SIZE)
        .take(PAGE_SIZE)
    {
        let bytes = match confine(&g.ctx.source_path, &d.path).await {
            Ok(c) => c.meta.len(),
            Err(_) => 0,
        };
        items.push(DocItem {
            id: d.id.clone(),
            title: title_of(d, rules),
            rel: rel_of(d, g.ctx, rules),
            bytes,
            modified: recency(d),
        });
    }
    let next_page = (page < pages).then_some(page as u64 + 1);
    Done {
        reply: Reply::json(&ListView::new(
            &g.name,
            page as u64,
            total as u64,
            next_page,
            items,
        )),
        row,
    }
}

// ---------------------------------------------------------------------------
// Read
// ---------------------------------------------------------------------------

/// Why a conversion failed: the code to answer, and whether the failure is a
/// property of the file (cacheable until it changes) or of the moment (a
/// failed read, a cancelled task: never cached).
struct Failure {
    code: Code,
    stable: bool,
}

impl Failure {
    fn of_file(code: Code) -> Self {
        Self { code, stable: true }
    }
    fn transient(code: Code) -> Self {
        Self {
            code,
            stable: false,
        }
    }
}

/// Convert one document to the final guest text (plan G6): render Markdown
/// to its HTML page (an HTML source is its own page), strip the kb-prompt
/// from that HTML (fail closed, before any redaction), redact the page,
/// `render_body` (second kb-prompt strip, second redaction, sanitiser) with
/// external URLs not printed and no inline images, `to_text` with the third
/// redaction pass.
async fn build_text(
    g: &Granted<'_>,
    id: &str,
    canon: &Path,
    is_markdown: bool,
) -> Result<CachedText, Failure> {
    let ctx = g.ctx;
    tracing::debug!(target: "kb_server::guest", kb = %g.name, doc = %id, "converting a document");
    let bytes = tokio::fs::read(canon)
        .await
        .map_err(|_| Failure::transient(Code::NotFound))?;
    let source = String::from_utf8(bytes).map_err(|_| Failure::of_file(Code::NotFound))?;
    let outbound = ctx.outbound.clone();
    let (html, hrefs) = tokio::task::spawn_blocking(move || -> Result<_, Failure> {
        // The kb-prompt strip is an HTML rewriter, so it runs on HTML: a
        // Markdown source is rendered first (`render_page` turns a code span
        // that merely MENTIONS the tag into escaped text, where the rewriter
        // would see a live open tag and drop the rest of the file). It runs
        // BEFORE any redaction: a rule that matches text abutting
        // the kb-prompt template tag (`\S+@\S+`, `password: .*`) could
        // swallow the opening tag, and nothing later would then see an
        // element. Failing closed.
        let page = if is_markdown {
            kb_core::markdown::render_page(&source)
        } else {
            source
        };
        let page =
            reader_html::strip_kb_prompt(&page).map_err(|_| Failure::of_file(Code::NotFound))?;
        let html = reader_html::redact_text(&page, outbound.as_deref());
        let hrefs = reader_html::relative_hrefs(&html);
        Ok((html, hrefs))
    })
    .await
    .map_err(|_| Failure::transient(Code::Unavailable))??;
    let resolved = resolve_links(ctx, canon, &hrefs).await;
    let outbound = ctx.outbound.clone();
    let kb = g.name.clone();
    let doc_name = canon.display().to_string();
    let text = tokio::task::spawn_blocking(move || -> Result<GuestText, Failure> {
        let rules = outbound.as_deref();
        let doc_href = |id: &str| format!("../d/{id}");
        let body = reader_html::render_body(
            &html,
            &RenderCtx {
                rules,
                resolved: &resolved,
                doc_href: &doc_href,
                max_data_image_bytes: 0,
                print_external_urls: false,
            },
        )
        .map_err(|e| {
            tracing::warn!(target: "kb_server::guest", kb = %kb, doc = %doc_name, error = %e, "guest could not render a document");
            Failure::of_file(Code::NotFound)
        })?;
        let links: HashMap<String, String> = resolved
            .values()
            .map(|id| (format!("../d/{id}"), id.clone()))
            .collect();
        let redact = |s: &str| reader_html::redact_text(s, rules);
        text::to_text(
            &body,
            &TextCtx {
                kb: &kb,
                links: &links,
                redact: Some(&redact),
            },
        )
        .map_err(|_| Failure::of_file(Code::TooLarge))
    })
    .await
    .map_err(|_| Failure::transient(Code::Unavailable))??;
    let rev = text::rev(text.text());
    Ok(CachedText { text, rev })
}

async fn read(call: &Call<'_>, grant: &[Granted<'_>], kb: &str, id: &str) -> Done {
    let outline = call.param("outline") == Some("1");
    let mut row = call.row(if outline { Verb::Outline } else { Verb::Read });
    let Some(g) = grant.iter().find(|g| g.name == kb && kb_name_ok(kb)) else {
        return call.refuse(row, Problem::not_in_grant(&granted_names(grant)));
    };
    row.kb = Some(g.name.clone());
    let not_found = || Problem::new(Code::NotFound, None);
    if !doc_id_ok(id) {
        return call.refuse(row, not_found());
    }
    let ctx = g.ctx;

    // 1. find and confine, exactly as the reader does: a missing row, a
    //    hidden one, a memory-category row and a path outside the source root
    //    all answer `not-found`.
    let doc = match ctx.storage.get_by_id(id.to_string()).await {
        Ok(Some(r)) if visible(&r) => r,
        Ok(_) => return call.refuse(row, not_found()),
        Err(_) => return call.refuse(row, Problem::new(Code::Unavailable, None)),
    };
    let Ok(boundary::Confined { canon, meta }) = confine(&ctx.source_path, &doc.path).await else {
        return call.refuse(row, not_found());
    };
    // The document is now known to exist and to be visible: from here every
    // refusal row names it (never before: a hidden or missing id must not
    // reach the log as if it existed).
    let rules = ctx.outbound.as_deref();
    let rel = rel_of(&doc, ctx, rules);
    row.doc = Some(doc.id.clone());
    row.rel = Some(rel.clone());
    // 2. only AFTER visibility: the size gate, a known kind.
    if meta.len() > call.rt.cfg.max_doc_bytes {
        return call.refuse(row, Problem::new(Code::TooLarge, None));
    }
    let Some(pipeline) = ctx.ext_map.pipeline(&canon) else {
        return call.refuse(row, not_found());
    };
    let is_markdown = matches!(pipeline, kb_core::extmap::Pipeline::Markdown);

    // 3. the converted text, from the cache when the file is unchanged.
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let key: TextKey = (
        g.name.clone(),
        doc.id.clone(),
        ctx.storage.index_generation(),
        mtime,
        meta.len(),
        String::new(),
    );
    let hit = call
        .rt
        .text_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key);
    let entry = match hit {
        Some(e) => e,
        None => {
            let entry = match build_text(g, &doc.id, &canon, is_markdown).await {
                Ok(c) => TextEntry::Ok(Arc::new(c)),
                // A failure that belongs to the FILE is cached like a success
                // (same key: it ends when the file changes), so a hostile
                // document does not repeat its parses on every request.
                Err(Failure { code, stable: true }) => TextEntry::Failed(code),
                Err(Failure { code, .. }) => return call.refuse(row, Problem::new(code, None)),
            };
            call.rt
                .text_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, entry.clone());
            entry
        }
    };
    let cached = match entry {
        TextEntry::Ok(c) => c,
        TextEntry::Failed(code) => return call.refuse(row, Problem::new(code, None)),
    };
    let t = &cached.text;
    let total = t.text().len();

    // 4. parameters. Everything below is cut from the cached FINAL text.
    if call.param("rev").is_some_and(|r| r != cached.rev) {
        return call.refuse(row, Problem::new(Code::DocChanged, None));
    }
    let bad = || Problem::new(Code::BadRequest, None);
    let finish_row = |mut row: NewAccess, offset: Option<u64>, limit: Option<u64>| {
        row.doc = Some(doc.id.clone());
        row.rel = Some(rel.clone());
        row.rev = Some(cached.rev.clone());
        row.offset = offset;
        row.limit = limit;
        row.doc_bytes = Some(total as u64);
        row
    };

    if outline {
        let headings = t
            .headings
            .iter()
            .map(|h| OutlineItem {
                id: h.id.clone(),
                level: h.level,
                text: h.text.clone(),
                offset: h.offset as u64,
            })
            .collect();
        // An outline answers within `max_read_bytes` like every other read:
        // the headings that fit, and `omitted` says how many were cut.
        let cap = usize::try_from(call.rt.cfg.max_read_bytes).unwrap_or(usize::MAX);
        let view = OutlineView::fit(&g.name, &doc.id, &cached.rev, total as u64, headings, cap);
        return Done {
            reply: Reply::json(&view),
            row: finish_row(row, None, None),
        };
    }

    let cap = usize::try_from(call.rt.cfg.max_read_bytes).unwrap_or(usize::MAX);
    let limit = match call.param("limit") {
        None => DEFAULT_READ_LIMIT.min(cap),
        Some(s) => match parse_u64(s) {
            Some(n) if n >= 1 => usize::try_from(n).unwrap_or(usize::MAX).min(cap),
            _ => return call.refuse(row, bad()),
        },
    };
    let as_json = match call.param("format") {
        None | Some("text") => false,
        Some("json") => true,
        Some(_) => return call.refuse(row, bad()),
    };
    // `sec` and `offset` together would make a window that never advances:
    // refuse the pair rather than loop an agent.
    let window = match (call.param("sec"), call.param("offset")) {
        (Some(_), Some(_)) => return call.refuse(row, bad()),
        (Some(sec), None) => match text::section_window(t, sec, limit) {
            Some(w) => w,
            None => return call.refuse(row, not_found()),
        },
        (None, offset) => {
            let offset = match offset {
                None => 0,
                Some(s) => match parse_u64(s) {
                    Some(n) => usize::try_from(n).unwrap_or(usize::MAX),
                    None => return call.refuse(row, bad()),
                },
            };
            match text::window(t.text(), offset, limit) {
                Some(w) => w,
                None => return call.refuse(row, bad()),
            }
        }
    };
    let slice = &t.text()[window.start..window.end];
    let reply = if as_json {
        Reply::json(&ReadView::new(
            &g.name,
            &doc.id,
            &cached.rev,
            window.start as u64,
            window.end as u64,
            total as u64,
            window.next_offset.map(|n| n as u64),
            slice,
        ))
    } else {
        // The default answer: the body is ONLY the window; what the daemon
        // says rides headers, which precede the body and cannot be forged by
        // it.
        let mut headers = vec![
            ("x-kb-doc", format!("{}/{}", g.name, doc.id)),
            ("x-kb-rev", cached.rev.clone()),
            (
                "x-kb-bytes",
                format!("{}-{}/{}", window.start, window.end, total),
            ),
        ];
        if let Some(n) = window.next_offset {
            headers.push(("x-kb-next-offset", n.to_string()));
        }
        Reply {
            status: StatusCode::OK,
            content_type: "text/plain; charset=utf-8",
            headers,
            body: slice.as_bytes().to_vec(),
            code: None,
        }
    };
    Done {
        reply,
        row: finish_row(row, Some(window.start as u64), Some(limit as u64)),
    }
}

// ---------------------------------------------------------------------------
// The store ticker and the access-log sync timer
// ---------------------------------------------------------------------------

/// What a grant looked like when the ticker last looked: the fields an
/// observed-change act records.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fields {
    label: String,
    kbs: Vec<String>,
    drop: bool,
    expires: i64,
}

/// Normalised exactly as the ledger stores a row, so a baseline read back from
/// the ledger compares equal to the record it came from.
fn fields_of(r: &TokenRecord) -> Fields {
    Fields {
        label: clean_field(&r.label, 64),
        kbs: r.kbs.iter().map(|k| clean_field(k, 128)).collect(),
        drop: r.drop,
        expires: r.expires,
    }
}

/// What was last observed: every grant seen (with its fields) and every one
/// seen revoked.
#[derive(Debug, Default)]
struct Known {
    fields: BTreeMap<String, Fields>,
    revoked: BTreeSet<String>,
}

fn known_from_records(recs: &[TokenRecord]) -> Known {
    let mut k = Known::default();
    for r in recs {
        k.fields.insert(r.id.clone(), fields_of(r));
        if r.revoked {
            k.revoked.insert(r.id.clone());
        }
    }
    k
}

/// The baseline for the FIRST tick after a boot, read from the ledger, so a
/// restart does not re-announce every grant.
fn known_from_acts(acts: &[Act]) -> Known {
    let mut ordered: Vec<&Act> = acts.iter().collect();
    ordered.sort_by_key(|a| a.seq);
    let mut k = Known::default();
    for a in ordered {
        let Some(g) = a.grant.as_deref() else {
            continue;
        };
        match a.kind {
            ActKind::GrantAppeared | ActKind::GrantChanged => {
                // A grant that appears again is no longer revoked: the ledger
                // writes `grant-appeared` exactly when a revoked record comes
                // back (see `plan`), and the baseline must follow it.
                if a.kind == ActKind::GrantAppeared {
                    k.revoked.remove(g);
                }
                k.fields.insert(
                    g.to_string(),
                    Fields {
                        label: a.label.clone().unwrap_or_default(),
                        kbs: a.kbs.clone().unwrap_or_default(),
                        drop: a.drop_flag.unwrap_or(false),
                        expires: a.expires.unwrap_or(0),
                    },
                );
            }
            ActKind::GrantRevoked => {
                k.revoked.insert(g.to_string());
            }
            _ => {}
        }
    }
    k
}

/// Was the token store last recorded as DENIED? Read from the ledger's last
/// `store-denied` / `store-ok`, so a restart neither repeats a `store-denied`
/// nor forgets that a `store-ok` is owed.
fn store_denied_from_acts(acts: &[Act]) -> bool {
    acts.iter()
        .filter(|a| matches!(a.kind, ActKind::StoreDenied | ActKind::StoreOk))
        .max_by_key(|a| a.seq)
        .is_some_and(|a| a.kind == ActKind::StoreDenied)
}

/// The observed-change acts between what was `known` and what the store holds
/// now: `grant-appeared` (also for a revoked record that came back),
/// `grant-changed`, `grant-revoked` (a record that vanished from the store
/// counts as revoked). Nothing when nothing changed; expiry is a clock, not a
/// change.
fn plan(known: &Known, now_recs: &[TokenRecord], at: i64) -> Vec<NewAct> {
    let act = |kind: ActKind, id: &str, f: Option<&Fields>| {
        let mut n = NewAct::new(at, kind, "daemon", Via::Daemon);
        n.grant = Some(id.to_string());
        if let Some(f) = f {
            if !f.label.is_empty() {
                n.label = Some(f.label.clone());
            }
            n.kbs = Some(f.kbs.clone());
            n.drop_flag = Some(f.drop);
            n.expires = Some(f.expires);
        }
        n
    };
    let mut out = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for r in now_recs {
        seen.insert(r.id.as_str());
        let f = fields_of(r);
        let was_revoked = known.revoked.contains(&r.id);
        match known.fields.get(&r.id) {
            None => out.push(act(ActKind::GrantAppeared, &r.id, Some(&f))),
            // A record whose `revoked` flipped back to false on disk: the
            // ledger says revoked while the token works, so write the act
            // that makes it true again (its fields ride along).
            Some(_) if was_revoked && !r.revoked => {
                out.push(act(ActKind::GrantAppeared, &r.id, Some(&f)))
            }
            Some(prev) if *prev != f => out.push(act(ActKind::GrantChanged, &r.id, Some(&f))),
            Some(_) => {}
        }
        if r.revoked && !was_revoked {
            out.push(act(ActKind::GrantRevoked, &r.id, None));
        }
    }
    for id in known.fields.keys() {
        if !seen.contains(id.as_str()) && !known.revoked.contains(id) {
            out.push(act(ActKind::GrantRevoked, id, None));
        }
    }
    out
}

/// One look at the token store: append the observed-change acts, so a CLI
/// revoke shows on the board without a guest request.
/// After an append ERROR the act may still have landed (the write succeeded,
/// the fsync did not): the flag must follow what the ledger now says, or the
/// next tick appends the same act again, every tick. A ledger that cannot be
/// read leaves the flag as it is.
async fn reseed_store_denied(state: &Arc<KbHandles>) {
    let st = Arc::clone(state);
    let _ = tokio::task::spawn_blocking(move || {
        let Some(rt) = st.guest.runtime() else {
            return;
        };
        if let Ok(ledger) = rt.acts.as_ref() {
            if let Ok(acts) = ledger.read_all() {
                rt.store_denied
                    .store(store_denied_from_acts(&acts), Ordering::Relaxed);
            }
        }
    })
    .await;
}

async fn store_tick(state: &Arc<KbHandles>) {
    let Some(rt) = state.guest.runtime() else {
        return;
    };
    // The ledger is down: nothing can be appended, and every call is paused.
    let Ok(ledger) = rt.acts.as_ref() else {
        return;
    };
    // Re-derive ONLY when it can matter. No other process appends to the acts
    // ledger (its head is in memory: a second writer would duplicate a seq and
    // the ledger would then pause everything; the CLI goes through the HTTP
    // API), and every append this process makes through `append_act` already
    // refreshes the cache. So a re-derive is useful when (a) the cached state
    // is the ERROR state (self-heal after a transient read error), or (b) the
    // ledger's head, read from memory with no file access, differs from the
    // cached one (an in-process append that bypassed `append_act`: only tests
    // do). When the head moved the budget is rebuilt too, so a `resumed` takes
    // effect. The budget is also (re)built here while it has never been built.
    {
        let st = Arc::clone(state);
        let _ = tokio::task::spawn_blocking(move || {
            let Some(rt) = st.guest.runtime() else {
                return;
            };
            let Ok(ledger) = rt.acts.as_ref() else {
                return;
            };
            let cached = rt.derived();
            let errored = cached.everything_paused.is_some();
            if errored || ledger.head_seq() != cached.head {
                rt.refresh_derived();
                let now = rt.derived();
                // A ledger that is STILL unreadable cannot yield a budget:
                // scanning 24 h of log on every tick to fail at the ledger
                // read would make a damaged ledger a log scanner.
                let healthy = now.everything_paused.is_none();
                if healthy && (errored || now.head != cached.head) {
                    rt.budget_rebuilt_at
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clear();
                    rebuild_budget(rt);
                }
            }
            if !rt.budget_built.load(Ordering::Acquire) && rt.derived().everything_paused.is_none()
            {
                rebuild_budget(rt);
            }
        })
        .await;
    }
    let at = chrono::Utc::now().timestamp();
    let Some(records) = boundary::snapshot(&rt.store).await else {
        // The flag follows the LEDGER: it is set only after the act landed, so
        // a failed append is retried on the next tick instead of being lost.
        if !rt.store_denied.load(Ordering::Relaxed) {
            let n = NewAct::new(at, ActKind::StoreDenied, "daemon", Via::Daemon);
            match announce(state, n).await {
                Ok(_) => rt.store_denied.store(true, Ordering::Relaxed),
                Err(e) => {
                    tracing::warn!(target: "kb_server::guest", error = %e, "could not record store-denied");
                    // The write may have landed before its fsync failed.
                    reseed_store_denied(state).await;
                }
            }
        }
        return;
    };
    if rt.store_denied.load(Ordering::Relaxed) {
        let n = NewAct::new(at, ActKind::StoreOk, "daemon", Via::Daemon);
        match announce(state, n).await {
            Ok(_) => rt.store_denied.store(false, Ordering::Relaxed),
            Err(e) => {
                tracing::warn!(target: "kb_server::guest", error = %e, "could not record store-ok");
                reseed_store_denied(state).await;
                return;
            }
        }
    }
    let prev = rt
        .last_snapshot
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let known = match prev {
        Some(p) => known_from_records(&p),
        None => {
            let l = Arc::clone(ledger);
            match tokio::task::spawn_blocking(move || l.read_all()).await {
                Ok(Ok(acts)) => known_from_acts(&acts),
                _ => {
                    tracing::warn!(target: "kb_server::guest", "could not read the acts ledger for the store baseline");
                    return;
                }
            }
        }
    };
    for n in plan(&known, &records, at) {
        if let Err(e) = announce(state, n).await {
            // An append whose fsync failed may still have landed, so the old
            // snapshot is no longer a truthful baseline (it would plan the
            // same act again every tick). Drop it: the next tick reads the
            // baseline back from the ledger.
            tracing::warn!(target: "kb_server::guest", error = %e, "could not record an observed grant change");
            *rt.last_snapshot.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return;
        }
    }
    *rt.last_snapshot.lock().unwrap_or_else(|e| e.into_inner()) = Some(records);
}

/// Start the guest surface's two background tasks: the 5 s token-store diff
/// and the 1 s access-log fsync. Both do nothing when the runtime is not
/// mounted (no task is started), and both exit on the shutdown watch (#13: an
/// in-process restart must not leave one behind). Also rebuilds the budget
/// aggregate from the log once, before the first request.
pub(crate) fn spawn_tasks(state: Arc<KbHandles>) -> Vec<tokio::task::JoinHandle<()>> {
    let Some(rt) = state.guest.runtime() else {
        return Vec::new();
    };
    rebuild_budget(rt);
    // The store-denied flag starts from what the ledger last said.
    if let Ok(ledger) = rt.acts.as_ref() {
        if let Ok(acts) = ledger.read_all() {
            rt.store_denied
                .store(store_denied_from_acts(&acts), Ordering::Relaxed);
        }
    }
    let mut tasks = Vec::new();

    let st = Arc::clone(&state);
    let mut shutdown = state.shutdown.subscribe();
    tasks.push(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(STORE_TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = ticker.tick() => {}
            }
            store_tick(&st).await;
        }
    }));

    let st = Arc::clone(&state);
    let mut shutdown = state.shutdown.subscribe();
    tasks.push(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(SYNC_TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = ticker.tick() => {}
            }
            let Some(rt) = st.guest.runtime() else {
                break;
            };
            if let Ok(log) = rt.access.as_ref() {
                let log = Arc::clone(log);
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(e) = log.sync() {
                        tracing::warn!(target: "kb_server::guest", error = %e, "could not fsync the guest access log");
                    }
                })
                .await;
            }
        }
    }));
    tasks
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::guest::acts::Act as ActRow;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn the_surface_is_exactly_g_v1_and_its_children() {
        for p in ["/g/v1", "/g/v1/", "/g/v1/search", "/g/v1/docs/a/b"] {
            assert!(under_surface(p), "{p}");
        }
        for p in [
            "/", "/g", "/g/v1x", "/g/v10/", "/api/kbs", "/g/v2/", "/G/v1",
        ] {
            assert!(!under_surface(p), "{p}");
        }
    }

    #[test]
    fn a_bearer_value_needs_one_header_the_bearer_scheme_and_one_space() {
        let ok = headers(&[("authorization", "Bearer abc")]);
        assert_eq!(bearer_value(&ok), Some("abc"));
        assert_eq!(
            bearer_value(&headers(&[("authorization", "bEaReR abc")])),
            Some("abc")
        );
        for bad in [
            headers(&[]),
            headers(&[("authorization", "Basic abc")]),
            headers(&[("authorization", "Bearer")]),
            headers(&[("authorization", "abc")]),
            headers(&[("authorization", "Bearer a"), ("authorization", "Bearer b")]),
            headers(&[("x-kb-token", "abc")]),
        ] {
            assert_eq!(bearer_value(&bad), None);
        }
    }

    #[test]
    fn routes_are_get_only_and_exact() {
        let get = Method::GET;
        assert_eq!(parse_route(&get, "/g/v1"), Route::Identity);
        assert_eq!(parse_route(&get, "/g/v1/"), Route::Identity);
        assert_eq!(parse_route(&get, "/g/v1/search"), Route::Search);
        assert_eq!(parse_route(&get, "/g/v1/docs"), Route::List);
        assert_eq!(
            parse_route(&get, "/g/v1/docs/notes/abc"),
            Route::Read("notes".into(), "abc".into())
        );
        for p in [
            "/g/v1/search/",
            "/g/v1/docs/",
            "/g/v1/docs/notes",
            "/g/v1/docs/notes/",
            "/g/v1/docs/notes/abc/x",
            "/g/v1/drops",
            "/g/v1/zzz",
        ] {
            assert_eq!(parse_route(&get, p), Route::Unknown, "{p}");
        }
        for m in [Method::HEAD, Method::POST, Method::DELETE, Method::PUT] {
            assert_eq!(parse_route(&m, "/g/v1/"), Route::Unknown, "{m}");
        }
    }

    #[test]
    fn the_two_pre_auth_answers_are_fixed() {
        let r = unauthorized();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        let mut names: Vec<_> = r.headers().keys().map(|k| k.as_str().to_string()).collect();
        names.sort();
        assert_eq!(names, vec!["cache-control", "www-authenticate"]);
        assert_eq!(r.headers()[header::WWW_AUTHENTICATE], "Bearer");
        let t = throttled(7);
        assert_eq!(t.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(t.headers()[header::RETRY_AFTER], "7");
    }

    fn act(seq: u64, at: i64, kind: ActKind, grant: &str) -> ActRow {
        ActRow {
            seq,
            at,
            kind,
            by: "op".into(),
            via: Via::Api,
            grant: Some(grant.into()),
            drop: None,
            why: None,
            reason: None,
            kb: None,
            rel: None,
            id: None,
            sha256: None,
            bytes: None,
            label: None,
            kbs: None,
            drop_flag: None,
            expires: None,
            refused: None,
            extra: BTreeMap::new(),
        }
    }

    fn row(at: i64, grant: &str) -> AccessRow {
        AccessRow {
            seq: at as u64,
            at,
            grant: grant.into(),
            verb: Verb::Read,
            kb: Some("k".into()),
            doc: Some("d".into()),
            rel: None,
            rev: None,
            offset: None,
            limit: None,
            doc_bytes: None,
            bytes_out: 1,
            q: None,
            q_len: None,
            hits: None,
            hit_ids: None,
            status: 200,
            code: None,
            net: "n".into(),
        }
    }

    #[test]
    fn a_resume_drops_only_that_grants_older_rows() {
        let acts = vec![
            act(1, 100, ActKind::Resumed, "aaaaaaaa"),
            act(2, 150, ActKind::Paused, "bbbbbbbb"),
            act(3, 200, ActKind::Resumed, "aaaaaaaa"),
        ];
        let cut = resume_cutoffs(&acts);
        assert_eq!(cut.get("aaaaaaaa"), Some(&200));
        assert_eq!(cut.get("bbbbbbbb"), None);
        let rows = vec![
            row(150, "aaaaaaaa"),
            row(200, "aaaaaaaa"),
            row(201, "aaaaaaaa"),
            row(150, "bbbbbbbb"),
        ];
        let kept: Vec<(String, i64)> = budget_rows(rows, &cut)
            .into_iter()
            .map(|r| (r.grant, r.at))
            .collect();
        assert_eq!(
            kept,
            vec![("aaaaaaaa".to_string(), 201), ("bbbbbbbb".to_string(), 150)]
        );
        // A resume of `*` is not a cut-off for anyone.
        let all = vec![act(1, 160, ActKind::Resumed, "*")];
        let cut = resume_cutoffs(&all);
        assert!(cut.is_empty(), "{cut:?}");
        let kept = budget_rows(vec![row(150, "bbbbbbbb"), row(170, "bbbbbbbb")], &cut);
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn a_resume_with_unknown_fields_is_not_honoured() {
        let mut a = act(1, 100, ActKind::Resumed, "aaaaaaaa");
        a.extra
            .insert("scope".into(), serde_json::Value::String("narrow".into()));
        assert!(resume_cutoffs(&[a]).is_empty());
    }

    fn rec(id: &str, label: &str, kbs: &[&str], revoked: bool) -> TokenRecord {
        let (_, mut r) = reader_tokens::issue(
            &reader_tokens::GUEST,
            label,
            kbs.iter().map(|s| s.to_string()).collect(),
            1_000,
            2_000,
            false,
        )
        .unwrap();
        r.id = id.to_string();
        r.revoked = revoked;
        r
    }

    #[test]
    fn the_store_plan_reports_appeared_changed_and_revoked_once() {
        let a = rec("aaaaaaaa", "one", &["x"], false);
        let acts = |p: &[NewAct]| -> Vec<(ActKind, String)> {
            p.iter()
                .map(|n| (n.kind, n.grant.clone().unwrap()))
                .collect()
        };
        // First sight: appeared.
        let p = plan(&Known::default(), std::slice::from_ref(&a), 5);
        assert_eq!(acts(&p), vec![(ActKind::GrantAppeared, "aaaaaaaa".into())]);
        // Nothing changed: nothing.
        let known = known_from_records(std::slice::from_ref(&a));
        assert!(plan(&known, std::slice::from_ref(&a), 6).is_empty());
        // A narrowed grant: changed.
        let b = rec("aaaaaaaa", "one", &["x", "y"], false);
        assert_eq!(
            acts(&plan(&known, std::slice::from_ref(&b), 7)),
            vec![(ActKind::GrantChanged, "aaaaaaaa".into())]
        );
        // Revoked on disk: one revoked, then never again.
        let mut r = a.clone();
        r.revoked = true;
        let p = plan(&known, std::slice::from_ref(&r), 8);
        assert_eq!(acts(&p), vec![(ActKind::GrantRevoked, "aaaaaaaa".into())]);
        let known2 = known_from_records(std::slice::from_ref(&r));
        assert!(plan(&known2, std::slice::from_ref(&r), 9).is_empty());
        // A record that vanished counts as revoked.
        assert_eq!(
            acts(&plan(&known, &[], 10)),
            vec![(ActKind::GrantRevoked, "aaaaaaaa".into())]
        );
    }

    #[test]
    fn the_baseline_read_back_from_the_ledger_equals_the_record_it_came_from() {
        let a = rec("aaaaaaaa", "Muse", &["notes", "docs"], false);
        let appeared = plan(&Known::default(), std::slice::from_ref(&a), 5)
            .into_iter()
            .next()
            .unwrap();
        let mut stored = act(1, 5, ActKind::GrantAppeared, "aaaaaaaa");
        stored.label = appeared.label.clone();
        stored.kbs = appeared.kbs.clone();
        stored.drop_flag = appeared.drop_flag;
        stored.expires = appeared.expires;
        let known = known_from_acts(&[stored]);
        assert!(
            plan(&known, std::slice::from_ref(&a), 6).is_empty(),
            "a restart must not re-announce an unchanged grant"
        );
    }

    // ----- runtime-backed tests: the budget, the resume, the ticker -----

    fn handles(tmp: &Path, extra: &str) -> Arc<KbHandles> {
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp, "t"));
        let beta = tmp.join("beta");
        std::fs::create_dir_all(&beta).unwrap();
        let toml = format!(
            "[kb.beta]\npath = \"{}\"\n[guest]\nenabled = true\nhostname = \"guest.example.com\"\ncorpora = [\"beta\"]\n{extra}",
            beta.display()
        );
        let cfg = kb_core::config::KbConfig::from_toml_str(&toml).expect("config parses");
        Arc::new(
            KbHandles::new("t".to_string(), paths, chrono::Utc::now())
                .with_config(cfg, tmp.join("kb.toml")),
        )
    }

    /// `n` distinct reads by `grant` at `at`, appended to the log and folded
    /// into both aggregates as the request path does.
    fn seed_reads(rt: &GuestRuntime, grant: &str, at: i64, n: usize) {
        for i in 0..n {
            let mut r = NewAccess::new(at, grant, Verb::Read, 200, "n");
            r.kb = Some("beta".into());
            r.doc = Some(format!("doc{i}"));
            r.bytes_out = 10;
            let stored = rt.access.as_ref().unwrap().append(r).unwrap();
            record(rt, &stored);
        }
    }

    fn resume(rt: &GuestRuntime, grant: &str, at: i64) -> Act {
        let mut n = NewAct::new(at, ActKind::Resumed, "op", Via::Api);
        n.grant = Some(grant.to_string());
        rt.append_act(n).unwrap()
    }

    fn kinds(rt: &GuestRuntime, kind: ActKind) -> usize {
        rt.acts
            .as_ref()
            .unwrap()
            .read_all()
            .unwrap()
            .iter()
            .filter(|a| a.kind == kind)
            .count()
    }

    /// Defect (b): the pause cache is refreshed by a human `resumed` BEFORE
    /// `on_act` rebuilds the budget. A call in that gap sees the OLD budget
    /// over its cap; it must be CONFIRMED against a fresh rebuild (which now
    /// honours the resume) and served, not paused again. Delete the rebuild in
    /// `confirm_trip` and this fails: a fresh `paused` act appears.
    #[tokio::test]
    async fn a_trip_in_the_gap_after_a_human_resume_is_served_and_writes_no_pause() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "docs_per_day = 2\n");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        seed_reads(rt, "aaaaaaaa", now - 100, 3);
        rt.budget_built.store(true, Ordering::Release);
        assert!(rt
            .budget
            .lock()
            .unwrap()
            .over_budget("aaaaaaaa", &budget_caps(rt), now)
            .is_some());
        // The human resume lands; `on_act` has NOT run yet.
        resume(rt, "aaaaaaaa", now);
        let st = Arc::clone(&h);
        let gate = tokio::task::spawn_blocking(move || confirm_trip(&st, "aaaaaaaa", now))
            .await
            .unwrap();
        assert_eq!(gate, Gate::Serve);
        assert_eq!(
            kinds(rt, ActKind::Paused),
            0,
            "no fresh pause after a resume"
        );
    }

    /// One trip writes ONE act, and a second call inside the confirmation
    /// interval is answered `paused` without another rebuild or another act.
    #[tokio::test]
    async fn one_trip_writes_one_pause_and_the_interval_bounds_rebuilds() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "docs_per_day = 2\n");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        seed_reads(rt, "aaaaaaaa", now - 100, 3);
        rt.budget_built.store(true, Ordering::Release);
        let st = Arc::clone(&h);
        let first = tokio::task::spawn_blocking(move || confirm_trip(&st, "aaaaaaaa", now))
            .await
            .unwrap();
        assert_eq!(first, Gate::Paused);
        assert_eq!(kinds(rt, ActKind::Paused), 1);
        assert!(rt.is_paused("aaaaaaaa"));
        // Inside the interval: paused again, no scan, no second act. Wipe the
        // log's view to prove no rebuild ran (a rebuild would put it back).
        *rt.budget.lock().unwrap() = Aggregates::default();
        let st = Arc::clone(&h);
        let second = tokio::task::spawn_blocking(move || confirm_trip(&st, "aaaaaaaa", now))
            .await
            .unwrap();
        assert_eq!(second, Gate::Paused);
        assert_eq!(kinds(rt, ActKind::Paused), 1);
        assert!(
            rt.budget
                .lock()
                .unwrap()
                .over_budget("aaaaaaaa", &budget_caps(rt), now)
                .is_none(),
            "no rebuild ran inside the interval"
        );
    }

    /// An unrelated act that lands between the decision and the append must not
    /// leave the grant refused with no `paused` act on record. Give up on the
    /// first moved head and the count is 0.
    #[tokio::test]
    async fn a_budget_pause_is_written_although_another_act_lands_first() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "docs_per_day = 2\n");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        seed_reads(rt, "aaaaaaaa", now - 100, 3);
        rt.budget_built.store(true, Ordering::Release);
        let st = Arc::clone(&h);
        let gate = tokio::task::spawn_blocking(move || {
            let rt = st.guest.runtime().unwrap();
            confirm_trip_with(&st, "aaaaaaaa", now, &mut |attempt| {
                if attempt == 0 {
                    store_act(rt, ActKind::StoreOk);
                }
            })
        })
        .await
        .unwrap();
        assert_eq!(gate, Gate::Paused);
        assert_eq!(kinds(rt, ActKind::Paused), 1);
        assert!(rt.is_paused("aaaaaaaa"));
    }

    /// The act that lands first is the operator's resume of this very grant:
    /// the decision is made again on a rebuild that honours it, so the call is
    /// served and no pause overwrites the resume. Append unconditionally after
    /// a moved head and a `paused` act appears.
    #[tokio::test]
    async fn a_resume_that_lands_while_a_budget_pause_is_decided_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "docs_per_day = 2\n");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        seed_reads(rt, "aaaaaaaa", now - 100, 3);
        rt.budget_built.store(true, Ordering::Release);
        let st = Arc::clone(&h);
        let gate = tokio::task::spawn_blocking(move || {
            let rt = st.guest.runtime().unwrap();
            confirm_trip_with(&st, "aaaaaaaa", now, &mut |attempt| {
                if attempt == 0 {
                    resume(rt, "aaaaaaaa", now);
                }
            })
        })
        .await
        .unwrap();
        assert_eq!(gate, Gate::Serve);
        assert_eq!(kinds(rt, ActKind::Paused), 0);
    }

    /// When every try loses its race the call is refused and the interval is
    /// NOT started, so the next call decides again at once. Leave the entry in
    /// `budget_rebuilt_at` and the last assertion fails.
    #[tokio::test]
    async fn a_budget_pause_that_lost_every_race_is_tried_again_by_the_next_call() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "docs_per_day = 2\n");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        seed_reads(rt, "aaaaaaaa", now - 100, 3);
        rt.budget_built.store(true, Ordering::Release);
        let st = Arc::clone(&h);
        let gate = tokio::task::spawn_blocking(move || {
            let rt = st.guest.runtime().unwrap();
            confirm_trip_with(&st, "aaaaaaaa", now, &mut |_| {
                store_act(rt, ActKind::StoreOk);
            })
        })
        .await
        .unwrap();
        assert_eq!(gate, Gate::Paused);
        assert_eq!(kinds(rt, ActKind::Paused), 0);
        let st = Arc::clone(&h);
        let next = tokio::task::spawn_blocking(move || confirm_trip(&st, "aaaaaaaa", now))
            .await
            .unwrap();
        assert_eq!(next, Gate::Paused);
        assert_eq!(kinds(rt, ActKind::Paused), 1);
    }

    /// Z3: `on_act` itself applies the resume rule. The ticker's re-derive used
    /// to hide a deleted rebuild here (it rebuilt up to 5 s later). Delete
    /// `rebuild_budget` from the `Resumed` arm of `on_act` and this fails.
    #[tokio::test]
    async fn on_act_rebuilds_the_budget_at_once_on_a_resume_and_leaves_the_board_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "docs_per_day = 2\n");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        seed_reads(rt, "aaaaaaaa", now - 100, 3);
        rt.budget_built.store(true, Ordering::Release);
        let board = rt.aggregates.lock().unwrap().stats("aaaaaaaa", now);
        assert_eq!(board.distinct_docs, 3);
        let act = resume(rt, "aaaaaaaa", now);
        let st = Arc::clone(&h);
        tokio::task::spawn_blocking(move || on_act(&st, &act))
            .await
            .unwrap();
        assert!(
            rt.budget
                .lock()
                .unwrap()
                .over_budget("aaaaaaaa", &budget_caps(rt), now)
                .is_none(),
            "a resumed grant has a fresh budget at once"
        );
        assert_eq!(
            rt.aggregates.lock().unwrap().stats("aaaaaaaa", now),
            board,
            "the board's numbers are never reset"
        );
    }

    /// Z2(iii): until the enforcement aggregate has been built a call that
    /// would be served answers `unavailable`, WITH its row. Replace the
    /// `budget_built` check with `Gate::Serve` and the first answer is 200.
    #[tokio::test]
    async fn a_call_is_unavailable_until_the_budget_was_built() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        // A token whose grant names nothing reachable: identity then needs no
        // corpus at all.
        let (token, rec) = reader_tokens::issue(
            &reader_tokens::GUEST,
            "t",
            vec!["nowhere".to_string()],
            now - 10,
            now + 1_000,
            false,
        )
        .unwrap();
        reader_tokens::write_record(rt.store.dir(), &rec).unwrap();
        let call = |h: &Arc<KbHandles>| {
            let req = Request::builder()
                .method("GET")
                .uri("/g/v1/")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap();
            let h = Arc::clone(h);
            async move { serve(&h, req).await }
        };
        assert!(!rt.budget_built.load(Ordering::Acquire));
        let r = call(&h).await;
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("unavailable"));
        let rows = rt.access.as_ref().unwrap().scan_since(0).unwrap();
        assert_eq!(rows.len(), 1, "the refusal is a row, not a silent answer");
        assert_eq!(rows[0].status, 503);
        // Built: the same call is served.
        assert!(rebuild_budget(rt));
        assert_eq!(call(&h).await.status(), StatusCode::OK);
    }

    /// W4: a call already queued behind the grant's lock when the operator
    /// revokes it answers the one 401, with no row. Delete the `still_live`
    /// check after the lock is taken and the queued call is served (200).
    #[tokio::test]
    async fn a_revoked_token_stops_a_call_that_was_already_waiting_for_its_turn() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        let (token, rec) = reader_tokens::issue(
            &reader_tokens::GUEST,
            "t",
            vec!["nowhere".to_string()],
            now - 10,
            now + 1_000,
            false,
        )
        .unwrap();
        reader_tokens::write_record(rt.store.dir(), &rec).unwrap();
        assert!(rebuild_budget(rt));
        let call = |h: &Arc<KbHandles>| {
            let req = Request::builder()
                .method("GET")
                .uri("/g/v1/")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap();
            let h = Arc::clone(h);
            async move { serve(&h, req).await }
        };
        // Prime the store's cache with the live record.
        assert_eq!(call(&h).await.status(), StatusCode::OK);
        let rows_before = rt.access.as_ref().unwrap().scan_since(0).unwrap().len();

        // Hold the grant's turn, queue a call behind it, then revoke.
        let lock = rt.grant_lock(&rec.id);
        let held = lock.lock().await;
        let waiting = tokio::spawn(call(&h));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut dead = rec.clone();
        dead.revoked = true;
        dead.revoked_at = Some(now);
        reader_tokens::write_record(rt.store.dir(), &dead).unwrap();
        // The store re-reads its directory at most every RECHECK.
        tokio::time::sleep(reader_tokens::RECHECK + Duration::from_secs(1)).await;
        drop(held);

        let r = waiting.await.unwrap();
        let (a, b) = (r, unauthorized());
        assert_eq!(a.status(), b.status());
        assert_eq!(a.headers(), b.headers());
        let body = axum::body::to_bytes(a.into_body(), 1 << 20).await.unwrap();
        assert!(body.is_empty());
        assert_eq!(
            rt.access.as_ref().unwrap().scan_since(0).unwrap().len(),
            rows_before,
            "a revoked call leaves no row"
        );
    }

    fn acts_file(tmp: &Path) -> std::path::PathBuf {
        kb_core::paths::KbPaths::rooted_at(tmp, "t")
            .guest_acts_dir()
            .join("acts.jsonl")
    }

    fn store_act(rt: &GuestRuntime, kind: ActKind) {
        let n = NewAct::new(chrono::Utc::now().timestamp(), kind, "daemon", Via::Daemon);
        rt.acts.as_ref().unwrap().append(n).unwrap();
    }

    /// Make the next append to the acts ledger fail while its content stays
    /// readable. `false` when this process can write through the permission
    /// (a superuser): the premise is then impossible and the caller returns.
    fn make_ledger_unappendable(path: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o400)).unwrap();
        std::fs::OpenOptions::new().append(true).open(path).is_err()
    }

    /// W5(a): the stamps are cleared BEFORE the resume's rebuild begins. The
    /// rebuild is held at its last step (the budget mutex) while the stamps
    /// are read. Move the `clear()` after `rebuild_budget` in `on_act` and the
    /// stamp is still there.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_resume_clears_the_confirmation_stamps_before_its_rebuild_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "docs_per_day = 2\n");
        let rt = h.guest.runtime().unwrap();
        rt.budget_built.store(true, Ordering::Release);
        rt.budget_rebuilt_at
            .lock()
            .unwrap()
            .insert("aaaaaaaa".to_string(), (Instant::now(), true));
        let act = resume(rt, "aaaaaaaa", chrono::Utc::now().timestamp());
        let scans = rt.budget_scans.load(Ordering::Relaxed);
        let held = rt.budget.lock().unwrap();
        let st = Arc::clone(&h);
        let worker = std::thread::spawn(move || on_act(&st, &act));
        let deadline = Instant::now() + Duration::from_secs(20);
        while rt.budget_scans.load(Ordering::Relaxed) == scans {
            assert!(Instant::now() < deadline, "the rebuild never began");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            rt.budget_rebuilt_at.lock().unwrap().is_empty(),
            "a call during the rebuild must find no stamp from before the resume"
        );
        drop(held);
        worker.join().unwrap();
    }

    /// W5(b): inside the interval after a rebuild that FAILED the answer is
    /// `unavailable`, never an unconfirmed `paused`. Drop the outcome from the
    /// stamp (return `Paused` inside the interval whatever it was) and the
    /// second call says `paused`.
    #[tokio::test]
    async fn after_a_failed_rebuild_the_next_calls_in_the_interval_are_unavailable() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "docs_per_day = 2\n");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        seed_reads(rt, "aaaaaaaa", now - 100, 3);
        rt.budget_built.store(true, Ordering::Release);
        // The log becomes unreadable after boot.
        let log = kb_core::paths::KbPaths::rooted_at(tmp.path(), "t")
            .guest_access_dir()
            .join("access.jsonl");
        std::fs::remove_file(&log).unwrap();
        std::fs::create_dir(&log).unwrap();
        for _ in 0..2 {
            let st = Arc::clone(&h);
            let gate = tokio::task::spawn_blocking(move || confirm_trip(&st, "aaaaaaaa", now))
                .await
                .unwrap();
            assert_eq!(gate, Gate::Unavailable);
        }
        assert_eq!(kinds(rt, ActKind::Paused), 0);
        assert_eq!(
            rt.budget_scans.load(Ordering::Relaxed),
            1,
            "one scan: the interval bounds the retries"
        );
    }

    /// W6: a ledger that stays damaged is not a reason to scan the access log
    /// on every tick. Remove the `healthy` condition in `store_tick` and the
    /// scan counter moves.
    #[tokio::test]
    async fn a_damaged_ledger_does_not_turn_the_ticker_into_a_log_scanner() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        assert!(rebuild_budget(rt));
        std::fs::write(acts_file(tmp.path()), b"{\"not\":\"an act\"}\n").unwrap();
        rt.refresh_derived();
        assert!(rt.derived().everything_paused.is_some());
        let scans = rt.budget_scans.load(Ordering::Relaxed);
        for _ in 0..3 {
            store_tick(&h).await;
        }
        assert_eq!(rt.budget_scans.load(Ordering::Relaxed), scans);
    }

    /// W6: an append that fails after its write landed leaves the flag false;
    /// it is re-seeded from the ledger. Remove the `reseed_store_denied` call
    /// from the store-denied arm and the flag stays false.
    #[tokio::test]
    async fn a_failed_store_denied_append_reseeds_the_flag_from_the_ledger() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        // The store denies everything; the ledger already says so (as if the
        // write had landed and only its fsync had failed).
        std::fs::create_dir_all(rt.store.dir()).unwrap();
        std::fs::write(rt.store.dir().join("zzzzzzzz.json"), b"{ not a record").unwrap();
        store_act(rt, ActKind::StoreDenied);
        assert!(!rt.store_denied.load(Ordering::Relaxed));
        if !make_ledger_unappendable(&acts_file(tmp.path())) {
            return;
        }
        store_tick(&h).await;
        assert!(rt.store_denied.load(Ordering::Relaxed));
    }

    /// W7: with the aggregate not built, one tick builds it. Remove the retry
    /// at the end of the ticker's first step and it stays unbuilt.
    #[tokio::test]
    async fn one_tick_builds_a_budget_that_was_never_built() {
        let tmp = tempfile::tempdir().unwrap();
        let h = handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        assert!(!rt.budget_built.load(Ordering::Acquire));
        store_tick(&h).await;
        assert!(rt.budget_built.load(Ordering::Acquire));
    }

    /// W7: after an append error the snapshot baseline is dropped. Remove the
    /// `last_snapshot = None` in the announce-error arm and the old one stays.
    #[tokio::test]
    async fn an_append_error_drops_the_snapshot_baseline() {
        let tmp = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().timestamp();
        let h = handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        store_act(rt, ActKind::StoreOk);
        rt.refresh_derived();
        let (_, record) = reader_tokens::issue(
            &reader_tokens::GUEST,
            "t",
            vec!["beta".to_string()],
            now - 10,
            now + 1_000,
            false,
        )
        .unwrap();
        reader_tokens::write_record(rt.store.dir(), &record).unwrap();
        *rt.last_snapshot.lock().unwrap() = Some(Arc::new(Vec::new()));
        if !make_ledger_unappendable(&acts_file(tmp.path())) {
            return;
        }
        store_tick(&h).await;
        assert!(rt.last_snapshot.lock().unwrap().is_none());
    }

    /// W7: boot on a ledger whose last store act is `store-denied`, with a
    /// readable store, writes exactly one `store-ok`. Remove the seed in
    /// `spawn_tasks` and it writes none.
    #[tokio::test]
    async fn boot_after_a_denied_store_writes_exactly_one_store_ok() {
        let tmp = tempfile::tempdir().unwrap();
        let h1 = handles(tmp.path(), "");
        store_act(h1.guest.runtime().unwrap(), ActKind::StoreDenied);
        let h2 = handles(tmp.path(), "");
        for t in spawn_tasks(Arc::clone(&h2)) {
            // nothing has been polled yet: the tasks never run
            t.abort();
        }
        store_tick(&h2).await;
        store_tick(&h2).await;
        assert_eq!(kinds(h2.guest.runtime().unwrap(), ActKind::StoreOk), 1);
    }

    #[test]
    fn the_unknown_verb_problem_lists_only_the_four_served_calls() {
        let p = unknown_verb_problem();
        assert_eq!(
            p.verbs,
            Some(vec!["identity", "search", "list", "read"]),
            "drop calls are not advertised before their unit lands"
        );
    }

    /// Z8: restarting on the same state directory must not re-announce grants
    /// already in the ledger.
    #[tokio::test]
    async fn a_second_boot_on_the_same_state_announces_no_grant_again() {
        let tmp = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().timestamp();
        let h1 = handles(tmp.path(), "");
        let rt1 = h1.guest.runtime().unwrap();
        for label in ["one", "two"] {
            let (_, rec) = reader_tokens::issue(
                &reader_tokens::GUEST,
                label,
                vec!["beta".to_string()],
                now - 10,
                now + 1_000,
                false,
            )
            .unwrap();
            reader_tokens::write_record(rt1.store.dir(), &rec).unwrap();
        }
        store_tick(&h1).await;
        assert_eq!(kinds(rt1, ActKind::GrantAppeared), 2);
        let h2 = handles(tmp.path(), "");
        store_tick(&h2).await;
        store_tick(&h2).await;
        assert_eq!(
            kinds(h2.guest.runtime().unwrap(), ActKind::GrantAppeared),
            2,
            "a restart re-announced a grant"
        );
    }

    #[test]
    fn a_record_that_comes_back_from_revoked_writes_the_act_that_makes_the_ledger_true() {
        let a = rec("aaaaaaaa", "one", &["x"], false);
        let mut revoked = a.clone();
        revoked.revoked = true;
        // The baseline says revoked; the store says live again.
        let known = known_from_records(std::slice::from_ref(&revoked));
        let p = plan(&known, std::slice::from_ref(&a), 9);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].kind, ActKind::GrantAppeared);
        // ...and the ledger's own baseline follows a `grant-appeared` after a
        // `grant-revoked` (a restart must not think it is still revoked).
        let mut appeared = act(1, 5, ActKind::GrantAppeared, "aaaaaaaa");
        appeared.label = Some("one".into());
        appeared.kbs = Some(vec!["x".into()]);
        appeared.drop_flag = Some(false);
        appeared.expires = Some(2_000);
        let again = act(3, 9, ActKind::GrantAppeared, "aaaaaaaa");
        let known = known_from_acts(&[appeared, act(2, 7, ActKind::GrantRevoked, "aaaaaaaa"), {
            let mut x = again;
            x.label = Some("one".into());
            x.kbs = Some(vec!["x".into()]);
            x.drop_flag = Some(false);
            x.expires = Some(2_000);
            x
        }]);
        assert!(known.revoked.is_empty(), "{:?}", known.revoked);
    }

    #[test]
    fn the_store_denied_flag_is_seeded_from_the_ledgers_last_word() {
        let ev = |seq, kind| ActRow {
            grant: None,
            ..act(seq, seq as i64, kind, "unused")
        };
        assert!(!store_denied_from_acts(&[]));
        assert!(store_denied_from_acts(&[ev(1, ActKind::StoreDenied)]));
        assert!(!store_denied_from_acts(&[
            ev(1, ActKind::StoreDenied),
            ev(2, ActKind::StoreOk)
        ]));
        assert!(store_denied_from_acts(&[
            ev(2, ActKind::StoreOk),
            ev(3, ActKind::StoreDenied),
            ev(1, ActKind::StoreDenied)
        ]));
    }
}
