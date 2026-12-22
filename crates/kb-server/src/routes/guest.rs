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
//! The floors are the reader's own, called, not copied: `boundary::{grant,
//! visible, confine, snapshot, match_token}`, `reader::{kb_name_ok,
//! doc_id_ok, resolve_links}` and `reader_html::{render_body, redact_text}`.

use crate::guest_runtime::{CachedText, GuestRuntime, TextKey};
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
use kb_core::guest::acts::{Act, ActKind, NewAct, Via};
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
use std::time::Duration;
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
/// Converted documents kept before the cache is dropped wholesale.
const TEXT_CACHE_MAX: usize = 32;
/// How often the token store is diffed against the last snapshot.
const STORE_TICK: Duration = Duration::from_secs(5);
/// How often the access log is fsynced.
const SYNC_TICK: Duration = Duration::from_secs(1);
/// The verbs this unit serves (the drop calls are the next unit's).
const SERVED_VERBS: [&str; 4] = ["identity", "search", "list", "read"];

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
    state: &'a Arc<KbHandles>,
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
            row: Some(row),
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
                let why = if r.revoked { "revoked" } else { "expired" };
                tracing::info!(target: "kb_server::guest", token_id = %r.id, client = %key, reason = why, "guest request with a dead token");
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
        tracing::info!(target: "kb_server::guest", token_id = %rec.id, client = %key, status = 429u16, "guest request throttled");
        return Reply::problem(&Problem::new(Code::RateLimited, Some(retry))).into_response();
    }

    let call = Call {
        state,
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

    // 2. paused: the cached view (this grant, `*`, an unreadable ledger).
    if rt.is_paused(&rec.id) {
        let reply = Reply::problem(&Problem::new(Code::Paused, None));
        return match verb {
            Some(v) => finish(&call, call_done(&call, v, reply)).await,
            None => reply.into_response(),
        };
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

    // 4. route.
    let Some(verb) = verb else {
        return Reply::problem(&Problem::unknown_verb()).into_response();
    };
    // Nothing is served that cannot be logged: check before doing the work.
    if rt.access.is_err() {
        return unavailable().into_response();
    }

    // 5. grant.
    let granted = grant(&rec.kbs, &rt.allowed, state);

    // 6. budget, then the call.
    if let Some(why) = budget_trip(&call) {
        pause_for_budget(&call, why).await;
        let reply = Reply::problem(&Problem::new(Code::Paused, None));
        return finish(&call, call_done(&call, verb, reply)).await;
    }
    let done = match route {
        Route::Identity => identity(&call, &granted).await,
        Route::Search => search(&call, &granted).await,
        Route::List => list(&call, &granted).await,
        Route::Read(kb, id) => read(&call, &granted, &kb, &id).await,
        Route::Unknown => return Reply::problem(&Problem::unknown_verb()).into_response(),
    };
    finish(&call, done).await
}

fn unavailable() -> Reply {
    Reply::problem(&Problem::new(Code::Unavailable, None))
}

fn call_done(call: &Call<'_>, verb: Verb, reply: Reply) -> Done {
    Done {
        reply,
        row: Some(call.row(verb)),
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

/// The access-log verb of a route (`None` for an unknown one: it is not a
/// call, and nothing leaves the machine with its answer).
fn route_verb(route: &Route, call: &Call<'_>) -> Option<Verb> {
    match route {
        Route::Identity => Some(Verb::Identity),
        Route::Search => Some(Verb::Search),
        Route::List => Some(Verb::List),
        Route::Read(..) => Some(if call.param("outline") == Some("1") {
            Verb::Outline
        } else {
            Verb::Read
        }),
        Route::Unknown => None,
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

/// An answer and the access row that must be written before it is sent
/// (`None` for the few answers that are not calls).
struct Done {
    reply: Reply,
    row: Option<NewAccess>,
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
async fn finish(call: &Call<'_>, done: Done) -> Response<Body> {
    let Done { reply, row } = done;
    let Some(mut row) = row else {
        return reply.into_response();
    };
    let Ok(log) = call.rt.access.as_ref() else {
        return unavailable().into_response();
    };
    row.status = reply.status.as_u16();
    row.bytes_out = reply.body.len() as u64;
    row.code = reply.code.clone();
    let log = Arc::clone(log);
    let stored = tokio::task::spawn_blocking(move || log.append(row)).await;
    match stored {
        Ok(Ok(stored)) => {
            record(call.rt, &stored);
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

/// `Some(why)` when this grant has REACHED a daily cap.
fn budget_trip(call: &Call<'_>) -> Option<&'static str> {
    call.rt
        .budget
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .over_budget(&call.rec.id, &budget_caps(call.rt), call.now)
}

/// Write `paused { grant, by: daemon, via: daemon, why }` once per trip. The
/// append is compare-and-append on the head this request read: when another
/// request (or an operator) appended first, this one writes nothing.
async fn pause_for_budget(call: &Call<'_>, why: &'static str) {
    let head = call.rt.derived().head;
    let mut n = NewAct::new(call.now, ActKind::Paused, "daemon", Via::Daemon);
    n.grant = Some(call.rec.id.clone());
    n.why = Some(why.to_string());
    let state = Arc::clone(call.state);
    let _ = tokio::task::spawn_blocking(move || {
        let Some(rt) = state.guest.runtime() else {
            return;
        };
        match rt.append_act_if(head, n) {
            Ok(act) => on_act(&state, &act),
            Err(e) => {
                tracing::debug!(target: "kb_server::guest", conflict = ?e, "budget pause not written");
            }
        }
    })
    .await;
}

/// For each grant (and `*`), the unix second of its newest honoured `resumed`
/// act. A resume with a field this binary does not know is not honoured, the
/// same rule `pause_state` applies.
fn resume_cutoffs(acts: &[Act]) -> BTreeMap<String, i64> {
    let mut out: BTreeMap<String, i64> = BTreeMap::new();
    for a in acts {
        if a.kind != ActKind::Resumed || !a.extra.is_empty() {
            continue;
        }
        if let Some(g) = a.grant.as_deref() {
            let e = out.entry(g.to_string()).or_insert(a.at);
            *e = (*e).max(a.at);
        }
    }
    out
}

/// The rows budget ENFORCEMENT counts: every row in the window except a
/// grant's rows at or before its last resume (its own, or `*`).
fn budget_rows(rows: Vec<AccessRow>, cutoffs: &BTreeMap<String, i64>) -> Vec<AccessRow> {
    let star = cutoffs.get("*").copied();
    rows.into_iter()
        .filter(|r| {
            let own = cutoffs.get(&r.grant).copied();
            let cut = match (own, star) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            cut.is_none_or(|c| r.at > c)
        })
        .collect()
}

/// Rebuild the enforcement aggregate from the log, leaving out each resumed
/// grant's rows older than its resume. BLOCKING. `aggregates` (the board's
/// numbers) is never touched.
fn rebuild_budget(rt: &GuestRuntime) {
    let (Ok(log), Ok(acts)) = (rt.access.as_ref(), rt.acts.as_ref()) else {
        return;
    };
    let now = chrono::Utc::now().timestamp();
    let rows = match log.scan_since(now - WINDOW_SECS) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(target: "kb_server::guest", error = %e, "could not rebuild the guest budget from the access log");
            return;
        }
    };
    let acts = match acts.read_all() {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!(target: "kb_server::guest", error = %e, "could not read the acts ledger to rebuild the guest budget");
            return;
        }
    };
    let rows = budget_rows(rows, &resume_cutoffs(&acts));
    *rt.budget.lock().unwrap_or_else(|e| e.into_inner()) = Aggregates::rebuild(&rows, now);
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
    manifest
        .verbs
        .retain(|v| SERVED_VERBS.contains(&v.name.as_str()));
    Done {
        reply: Reply::json(&manifest),
        row: Some(row),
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
    // BM25 runs over the RAW indexed text while redaction only shapes what is
    // shown, so a hit list would confirm a guessed secret. A query the
    // corpus's own rules would rewrite is answered with no hits at all (never
    // a refusal), and the row keeps its length only, never the text.
    let rules = g.ctx.outbound.as_deref();
    let probing = reader_html::redact_text(&q, rules) != q;
    if !probing {
        row.q = Some(q.clone());
    }
    let mut hits = Vec::new();
    let mut ids = Vec::new();
    if !probing {
        if let Err(e) = g.ctx.storage.ensure_fts_index().await {
            tracing::warn!(target: "kb_server::guest", kb = %g.name, error = %e, "guest could not ensure the FTS index");
            return call.refuse(row, Problem::new(Code::Unavailable, None));
        }
        let found = match g
            .ctx
            .storage
            .bm25_query(q.clone(), (limit * 2) as u32, g.ctx.typo_tolerance)
            .await
        {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!(target: "kb_server::guest", kb = %g.name, error = %e, "guest search failed");
                return call.refuse(row, Problem::new(Code::Unavailable, None));
            }
        };
        for d in found.iter().filter(|d| visible(d)).take(limit) {
            ids.push(d.id.clone());
            hits.push(Hit {
                id: d.id.clone(),
                title: title_of(d, rules),
                rel: rel_of(d, g.ctx, rules),
                snippet: shown(d.summary.as_deref().unwrap_or(""), rules, 300),
            });
        }
    }
    row.hits = Some(hits.len() as u64);
    row.hit_ids = Some(ids);
    Done {
        reply: Reply::json(&SearchView::new(&g.name, hits)),
        row: Some(row),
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
        row: Some(row),
    }
}

// ---------------------------------------------------------------------------
// Read
// ---------------------------------------------------------------------------

/// Convert one document to the final guest text (plan G6): redact the SOURCE,
/// render Markdown, `render_body` (kb-prompt strip, second redaction,
/// sanitiser) with external URLs not printed and no inline images, `to_text`
/// with the third redaction pass. `Err` is the code to answer.
async fn build_text(g: &Granted<'_>, canon: &Path, is_markdown: bool) -> Result<CachedText, Code> {
    let ctx = g.ctx;
    let bytes = tokio::fs::read(canon).await.map_err(|_| Code::NotFound)?;
    let source = String::from_utf8(bytes).map_err(|_| Code::NotFound)?;
    let outbound = ctx.outbound.clone();
    let (html, hrefs) = tokio::task::spawn_blocking(move || {
        let redacted = reader_html::redact_text(&source, outbound.as_deref());
        let html = if is_markdown {
            kb_core::markdown::render_page(&redacted)
        } else {
            redacted
        };
        let hrefs = reader_html::relative_hrefs(&html);
        (html, hrefs)
    })
    .await
    .map_err(|_| Code::Unavailable)?;
    let resolved = resolve_links(ctx, canon, &hrefs).await;
    let outbound = ctx.outbound.clone();
    let kb = g.name.clone();
    let doc_name = canon.display().to_string();
    let text = tokio::task::spawn_blocking(move || -> Result<GuestText, Code> {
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
            Code::NotFound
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
        .map_err(|_| Code::TooLarge)
    })
    .await
    .map_err(|_| Code::Unavailable)??;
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
    let cached = call
        .rt
        .text_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned();
    let cached = match cached {
        Some(c) => c,
        None => match build_text(g, &canon, is_markdown).await {
            Ok(c) => {
                let c = Arc::new(c);
                let mut cache = call.rt.text_cache.lock().unwrap_or_else(|e| e.into_inner());
                if cache.len() >= TEXT_CACHE_MAX {
                    cache.clear();
                }
                cache.insert(key, Arc::clone(&c));
                c
            }
            Err(code) => return call.refuse(row, Problem::new(code, None)),
        },
    };
    let t = &cached.text;
    let total = t.text().len();

    // 4. parameters. Everything below is cut from the cached FINAL text.
    if call.param("rev").is_some_and(|r| r != cached.rev) {
        return call.refuse(row, Problem::new(Code::DocChanged, None));
    }
    let rules = ctx.outbound.as_deref();
    let rel = rel_of(&doc, ctx, rules);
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
        let view = OutlineView::new(&g.name, &doc.id, &cached.rev, total as u64, headings);
        return Done {
            reply: Reply::json(&view),
            row: Some(finish_row(row, None, None)),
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
        row: Some(finish_row(
            row,
            Some(window.start as u64),
            Some(limit as u64),
        )),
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

/// The observed-change acts between what was `known` and what the store holds
/// now: `grant-appeared`, `grant-changed`, `grant-revoked` (a record that
/// vanished from the store counts as revoked). Nothing when nothing changed;
/// expiry is a clock, not a change.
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
        match known.fields.get(&r.id) {
            None => out.push(act(ActKind::GrantAppeared, &r.id, Some(&f))),
            Some(prev) if *prev != f => out.push(act(ActKind::GrantChanged, &r.id, Some(&f))),
            Some(_) => {}
        }
        if r.revoked && !known.revoked.contains(&r.id) {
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
async fn store_tick(state: &Arc<KbHandles>) {
    let Some(rt) = state.guest.runtime() else {
        return;
    };
    // The ledger is down: nothing can be appended, and every call is paused.
    let Ok(ledger) = rt.acts.as_ref() else {
        return;
    };
    // Another process (the operator CLI) may have appended since: re-derive,
    // and when the head moved rebuild the budget so a `resumed` it wrote
    // takes effect here too. Our own appends keep the cache in step, so a
    // quiet tick finds the head unchanged.
    {
        let st = Arc::clone(state);
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(rt) = st.guest.runtime() {
                let before = rt.derived().head;
                rt.refresh_derived();
                if rt.derived().head != before {
                    rebuild_budget(rt);
                }
            }
        })
        .await;
    }
    let at = chrono::Utc::now().timestamp();
    let Some(records) = boundary::snapshot(&rt.store).await else {
        if !rt.store_denied.swap(true, Ordering::Relaxed) {
            let n = NewAct::new(at, ActKind::StoreDenied, "daemon", Via::Daemon);
            if let Err(e) = announce(state, n).await {
                tracing::warn!(target: "kb_server::guest", error = %e, "could not record store-denied");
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
            // Keep the old snapshot: the next tick plans the rest again.
            tracing::warn!(target: "kb_server::guest", error = %e, "could not record an observed grant change");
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
        // `*` resumes everyone.
        let mut star = BTreeMap::new();
        star.insert("*".to_string(), 160);
        let kept = budget_rows(vec![row(150, "bbbbbbbb"), row(170, "bbbbbbbb")], &star);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].at, 170);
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
}
