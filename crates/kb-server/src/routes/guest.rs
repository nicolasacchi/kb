//! The guest Host's surface: `/g/v1` identity, search, list and read, and the
//! three drop calls (submit, list, withdraw).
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
//! read by ONE call only, the drop submit, after every gate below, capped
//! while it is buffered and under a timeout; no other call reads a body, and
//! none is read before a token validates.
//!
//! LOCK ORDER. A call takes, in this order and never the reverse:
//!   1. the grant's ASYNC lock (`GuestRuntime::grant_lock`), right after the
//!      rate limit, held until the call's access row is stored;
//!   2. a drop call (submit, list, withdraw) then takes the ASYNC
//!      `GuestRuntime::drops_lock`, held across one `spawn_blocking` closure;
//!      the retention sweep takes `drops_lock` ALONE and never a grant lock;
//!   3. then only leaf std mutexes, each for a short section that never
//!      contains an `.await` and never another lock of this list: `budget`,
//!      `aggregates`, `text_cache`, `grant_throttled`, `budget_rebuilt_at`,
//!      the drop index, the last-use map (inside `touch`), the `derived`
//!      RwLock; and, on blocking threads only, the acts-ledger and access-log
//!      mutexes. (The withdraw also takes the config's async READ lock, once,
//!      to list the corpora's capture directories; the read guard is gone
//!      before any other wait.)
//!
//! Nothing that holds `drops_lock` waits for a grant's lock (the operator's
//! promote, reject and restore, in `routes::guest_api`, take `drops_lock`
//! first, in a task of their own that keeps it until the work ends, and never
//! a grant lock), and no code that holds a std guard waits for the grant lock
//! or `drops_lock`. `on_act` never takes either. Of the background
//! tasks only the store ticker takes a lock, for the index heal, for the
//! retention sweep and for each act it writes (`announce`): `drops_lock`
//! alone, one job at a time, never a grant lock and nothing above it;
//! everything else they do takes leaves only. So the groups cannot deadlock.
//!
//! A CALL RUNS TO ITS END. `serve` runs everything after its path check in its
//! own task and awaits that task: a client that hangs up drops the awaiting
//! future, not the call, so its work, its access row and both locks live until
//! the row is stored. Waiting for the grant's lock is bounded (30 s,
//! `GRANT_LOCK_WAIT_MS`): past it the call answers `unavailable`, with its row,
//! unless its key was revoked meanwhile (then the one 401, no row). A drop call
//! admitted by a runtime that has since been shut down or replaced does not
//! act: after the lock and again after the body it answers `unavailable`.
//!
//! NOTHING DECIDED BEFORE A WAIT IS TRUSTED AFTER IT. Before the grant's lock
//! only the route and the per-token budget are decided. After the lock the
//! call is rebuilt from the token record the liveness re-check returns (what
//! it may reach, whether it may drop, the time). After the drop body is
//! buffered liveness is checked once more (the one 401, no row), and the
//! submit and the withdraw decide "is this grant paused" on the same
//! `derived()` view their append is conditioned on.
//!
//! The floors are the reader's own, called, not copied: `boundary::{grant,
//! visible, confine, snapshot, match_token}`, `reader::{kb_name_ok,
//! doc_id_ok, resolve_links}` and `reader_html::{render_body, redact_text}`.

use crate::guest_runtime::{CachedText, Derived, GuestRuntime, IndexedDrop, TextEntry, TextKey};
use crate::routes::boundary::{
    self, client_ip, confine, grant, limiter_key, match_token, visible, Granted, TokenMatch,
};
use crate::routes::guest_api::{capture_dirs, unfinished_promote, CaptureDir};
use crate::routes::reader::{doc_id_ok, kb_name_ok, resolve_links};
use crate::state::{KbContext, KbHandles};
use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, HeaderMap, HeaderValue, Method, Request, Response, StatusCode},
};
use futures::StreamExt as _;
use kb_core::guest::access::{
    AccessRow, Aggregates, Caps as BudgetCaps, NewAccess, Verb, WINDOW_SECS,
};
use kb_core::guest::acts::{Act, ActKind, Conflict, DropState, NewAct, Via};
use kb_core::guest::drops::{self, DropMeta, DropRefusal, Submission};
use kb_core::guest::render::{
    Budget, Caps, Code, CorpusView, DocItem, DropItem, DropLimits, DropQuota, DropReceipt,
    DropsView, Hit, Limits, ListView, Manifest, OutlineItem, OutlineView, Problem, PromotedRef,
    ReadView, SearchView, Withdrawn,
};
use kb_core::guest::text::{self, GuestText, TextCtx};
use kb_core::guest::{clean_field, net_key};
use kb_core::reader_html::{self, RenderCtx};
use kb_core::reader_tokens::{self, TokenRecord};
use kb_core::storage::lance::DocSummary;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::Instrument;

/// `GET /g/v1/sessions` and `GET /g/v1/sessions/{id}`: a child module, so it
/// shares this file's private call plumbing (`Call`, `Done`, `Reply`) and adds
/// no route.
#[path = "guest_sessions.rs"]
mod guest_sessions;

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
/// How often a budget pause, a submit or a withdraw is decided again when
/// another act lands between its decision and its append.
const ACT_TRIES: usize = 5;
/// How often the token store is diffed against the last snapshot.
const STORE_TICK: Duration = Duration::from_secs(5);
/// How often the access log is fsynced.
const SYNC_TICK: Duration = Duration::from_secs(1);
/// The four read verbs: every grant has them.
const READ_VERBS: [&str; 4] = ["identity", "search", "list", "read"];
/// A rejected or withdrawn drop keeps its body this long after the decision.
const DROP_BODY_KEEP_SECS: i64 = 30 * 86_400;
/// One day, for the `drops_per_day` count.
const DAY_SECS: i64 = 86_400;
/// How often the retention sweep runs after the one at boot.
const SWEEP_EVERY: Duration = Duration::from_secs(3_600);
/// A file in the drops directory that belongs to no drop the ledger knows is
/// removed once it is this old (seconds).
const ORPHAN_GRACE_SECS: i64 = 3_600;

/// The two session calls: only a key that carries the `sessions` grant, while
/// `[guest] session_roots` lists at least one directory, has them.
const SESSION_VERBS: [&str; 2] = ["sessions", "session"];

/// The calls that exist FOR THIS GRANT, from the one verb table: what the
/// self-description lists AND what an `unknown-verb` answer lists. The three
/// drop verbs only when the grant can drop; the two session verbs only when
/// it can follow sessions.
fn served_verbs(can_drop: bool, can_sessions: bool) -> Vec<&'static str> {
    kb_core::guest::render::VERBS
        .iter()
        .map(|v| v.name)
        .filter(|n| {
            if SESSION_VERBS.contains(n) {
                can_sessions
            } else {
                can_drop || READ_VERBS.contains(n)
            }
        })
        .collect()
}

/// `unknown-verb`, listing only the calls this grant can make.
fn unknown_verb_problem(can_drop: bool, can_sessions: bool) -> Problem {
    let mut p = Problem::unknown_verb();
    p.verbs = Some(served_verbs(can_drop, can_sessions));
    p
}

/// May this grant follow sessions? The grant carries `sessions` AND
/// `[guest] session_roots` names at least one usable directory. With either
/// missing the two calls do not exist (`unknown-verb`).
fn can_sessions(rt: &GuestRuntime, rec: &TokenRecord) -> bool {
    rec.sessions && !rt.cfg.session_roots_clean().is_empty()
}

/// May this grant drop? The grant carries `drop` AND `[guest] drops` is on.
fn can_drop(rt: &GuestRuntime, rec: &TokenRecord) -> bool {
    rec.drop && rt.cfg.drops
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
    let (parts, body) = req.into_parts();
    // The call runs in its OWN task: a client that hangs up drops this future,
    // never the call, which runs to its end (its work, its access row, its
    // locks held until the row is stored). A panicked task answers
    // `unavailable`.
    let (st, rt) = (Arc::clone(state), Arc::clone(rt));
    let task = tokio::spawn(async move { handle(&st, &rt, parts, body).instrument(span).await });
    match task.await {
        Ok(resp) => resp,
        Err(_) => unavailable().into_response(),
    }
}

/// Everything about one request the handlers share.
struct Call<'a> {
    state: &'a Arc<KbHandles>,
    rt: &'a Arc<GuestRuntime>,
    rec: &'a TokenRecord,
    /// The hash of the presented token, to re-check liveness after a wait.
    hash: &'a str,
    now: i64,
    /// The client's coarse network, for the access row.
    net: String,
    /// The parsed query string (first occurrence of a key wins).
    query: Vec<(String, String)>,
    /// May this grant make the three drop calls?
    can_drop: bool,
    /// May this grant make the two session calls?
    can_sessions: bool,
    /// Read only for the call that defines it (`Content-Type` and
    /// `Content-Length` for the submit, `If-None-Match` for the list).
    content_type: Option<String>,
    content_length: Option<u64>,
    if_none_match: Option<String>,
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
    body: Body,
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

    let route = parse_route(&parts.method, parts.uri.path());

    // The grant's calls are SERIALISED from here (the pause check) to the
    // stored access row: a cap can then be overshot by at most one answer,
    // however many calls arrive at once. See the lock order in the module doc.
    // The wait is bounded: a grant whose submits stall on bodies must not
    // build an endless queue in front of its own reads.
    let lock = rt.grant_lock(&rec.id);
    let _serial = match tokio::time::timeout(rt.grant_lock_wait(), lock.lock()).await {
        Ok(guard) => guard,
        Err(_) => {
            // One answer for a key revoked while its calls queue: the uniform
            // 401, no row. A live key gets `unavailable`, with its row.
            let Some(fresh) = live_record(rt, &hash, &rec.id).await else {
                return unauthorized();
            };
            let now = chrono::Utc::now().timestamp();
            let call = make_call(state, rt, &fresh, &hash, now, &parts, &route, client);
            let route = demote_session_route(route, &call);
            let verb = route_verb(&route, &call);
            return finish(
                &call,
                call.refuse(call.row(verb), Problem::new(Code::Unavailable, None)),
            )
            .await;
        }
    };

    // A call that waited its turn may have waited past a revocation or a
    // rewrite of its record: liveness is decided again now, against the store
    // as it is, and the call is rebuilt from the record it returns. Anything
    // but the same live record is the one 401 (no row, no charge). This takes
    // no lock of its own: `snapshot` reads the store, it does not touch the
    // runtime's mutexes.
    let Some(fresh) = live_record(rt, &hash, &rec.id).await else {
        return unauthorized();
    };
    let rec = &fresh;
    let now = chrono::Utc::now().timestamp();
    let call = make_call(state, rt, rec, &hash, now, &parts, &route, client);
    let route = demote_session_route(route, &call);
    let verb = route_verb(&route, &call);

    // A drop call admitted by a runtime that has since been shut down or
    // replaced (a config save restarts it in process) must not act: its files
    // and its act would land in a runtime that is going away, under `[guest]`
    // values that may have changed.
    if is_drop_route(&route) && shutting_down(state) {
        return finish(
            &call,
            call.refuse(call.row(verb), Problem::new(Code::Unavailable, None)),
        )
        .await;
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
        return finish(
            &call,
            call.refuse(
                call.row(verb),
                unknown_verb_problem(call.can_drop, call.can_sessions),
            ),
        )
        .await;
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
        Route::DropSubmit => match drop_submit(&call, body).await {
            Some(done) => done,
            // Revoked while the body was arriving: the one 401, no row.
            None => return unauthorized(),
        },
        Route::DropsList => drops_list(&call, &granted).await,
        Route::Withdraw(id) => withdraw(&call, &id).await,
        Route::Sessions => guest_sessions::list_sessions(&call).await,
        Route::Session(id) => guest_sessions::read_session(&call, &id).await,
        Route::Unknown => call.refuse(
            call.row(verb),
            unknown_verb_problem(call.can_drop, call.can_sessions),
        ),
    };
    finish(&call, done).await
}

/// Is this one of the three drop calls (the ones that write or purge)?
fn is_drop_route(route: &Route) -> bool {
    matches!(
        route,
        Route::DropSubmit | Route::DropsList | Route::Withdraw(_)
    )
}

/// Has the daemon's shutdown signal fired? The same watch an in-process
/// restart trips (`KbHandles::shutdown`).
pub(crate) fn shutting_down(state: &KbHandles) -> bool {
    *state.shutdown.borrow()
}

/// One WARN for a drop-store failure, behind the runtime's log limiter (a full
/// disk must not let a guest write a line per call). `subject` is a grant id or
/// a drop id, never guest text; `err` is the I/O error. The rest go to debug.
pub(crate) fn warn_limited(
    rt: &GuestRuntime,
    what: &'static str,
    subject: &str,
    err: &dyn std::fmt::Display,
) {
    if rt.drop_log.allow(&format!("{what}|{subject}")) {
        tracing::warn!(target: "kb_server::guest", subject = %subject, error = %err, "{what}");
    } else {
        tracing::debug!(target: "kb_server::guest", subject = %subject, error = %err, "{what}");
    }
}

/// The live record behind `hash`, re-read from the token store, when it is
/// still the grant `id`. Anything else (revoked, expired, gone, another
/// grant, an unreadable store) is `None`.
async fn live_record(rt: &GuestRuntime, hash: &str, id: &str) -> Option<TokenRecord> {
    let records = boundary::snapshot(&rt.store).await?;
    let now = chrono::Utc::now().timestamp();
    match match_token(&records, rt.store.family(), hash, now) {
        TokenMatch::Live(r) if r.id == id => Some(r.clone()),
        _ => None,
    }
}

/// Everything about one request the handlers share, for the record `rec` as of
/// `now`. Built once before the grant's lock (only to answer a lock timeout)
/// and once after it from the fresh record.
#[allow(clippy::too_many_arguments)]
fn make_call<'a>(
    state: &'a Arc<KbHandles>,
    rt: &'a Arc<GuestRuntime>,
    rec: &'a TokenRecord,
    hash: &'a str,
    now: i64,
    parts: &axum::http::request::Parts,
    route: &Route,
    client: Option<IpAddr>,
) -> Call<'a> {
    let header_text = |name: header::HeaderName| {
        parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    Call {
        state,
        rt,
        rec,
        hash,
        now,
        can_drop: can_drop(rt, rec),
        can_sessions: can_sessions(rt, rec),
        content_type: (*route == Route::DropSubmit)
            .then(|| header_text(header::CONTENT_TYPE))
            .flatten(),
        content_length: (*route == Route::DropSubmit)
            .then(|| header_text(header::CONTENT_LENGTH))
            .flatten()
            .and_then(|v| v.trim().parse().ok()),
        if_none_match: (*route == Route::DropsList)
            .then(|| header_text(header::IF_NONE_MATCH))
            .flatten(),
        net: client.map(net_key).unwrap_or_else(|| "unknown".to_string()),
        query: form_urlencoded::parse(parts.uri.query().unwrap_or("").as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect(),
    }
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
    /// `POST /g/v1/drops`.
    DropSubmit,
    /// `GET /g/v1/drops`.
    DropsList,
    /// `DELETE /g/v1/drops/{id}`: the id as sent (its SHAPE is checked by the
    /// handler, so a malformed one answers like an unknown one).
    Withdraw(String),
    /// `GET /g/v1/sessions`.
    Sessions,
    /// `GET /g/v1/sessions/{id}`: the id as sent (its SHAPE is checked by the
    /// handler, so a malformed one answers like an unknown one).
    Session(String),
    Unknown,
}

/// A session call from a key that cannot follow sessions is a call that names
/// no verb of this surface: `unknown-verb`, listing only what exists for it.
fn demote_session_route(route: Route, call: &Call<'_>) -> Route {
    match route {
        Route::Sessions | Route::Session(_) if !call.can_sessions => Route::Unknown,
        r => r,
    }
}

/// The seven calls, each with its one method: `HEAD` and every other method
/// are an unknown verb.
fn parse_route(method: &Method, path: &str) -> Route {
    let Some(rest) = path.strip_prefix(SURFACE) else {
        return Route::Unknown;
    };
    if method == Method::POST {
        return if rest == "/drops" {
            Route::DropSubmit
        } else {
            Route::Unknown
        };
    }
    if method == Method::DELETE {
        return match rest.strip_prefix("/drops/") {
            Some(id) if !id.is_empty() && !id.contains('/') => Route::Withdraw(id.to_string()),
            _ => Route::Unknown,
        };
    }
    if method != Method::GET {
        return Route::Unknown;
    }
    match rest {
        "" | "/" => Route::Identity,
        "/search" => Route::Search,
        "/docs" => Route::List,
        "/drops" => Route::DropsList,
        "/sessions" => Route::Sessions,
        _ => {
            if let Some(id) = rest.strip_prefix("/sessions/") {
                return if !id.is_empty() && !id.contains('/') {
                    Route::Session(id.to_string())
                } else {
                    Route::Unknown
                };
            }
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
        Route::DropSubmit => Verb::Drop,
        Route::DropsList => Verb::Drops,
        Route::Withdraw(_) => Verb::Withdraw,
        Route::Sessions => Verb::Sessions,
        Route::Session(_) => Verb::Session,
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
    for attempt in 0..ACT_TRIES {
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
///
/// Under `drops_lock`: the ticker writes one act per key it sees for the first
/// time, in a row, and each one moves the head a submit's own append is
/// conditioned on. A submit also stores its files between the two, so it could
/// lose every try to such a burst and answer `unavailable`. Taken per act, not
/// for the burst, so a waiting submit goes in between.
async fn announce(state: &Arc<KbHandles>, new: NewAct) -> Result<Act, String> {
    let Some(rt) = state.guest.runtime() else {
        return Err("unmounted".to_string());
    };
    let _drops = rt.drops_lock.lock().await;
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
    // What is left of the drop budgets: the same derivation the submit uses
    // (`drop_usage`, from the in-memory index). A grant that cannot drop has
    // nothing left to file, and a drop store or ledger that cannot be read
    // reports the budgets as used up: identity still answers (the read calls
    // do not depend on the drop store).
    let (pending_used, today_used) = if call.can_drop {
        drop_usage(rt, &call.rec.id, call.now).unwrap_or((u64::MAX, u64::MAX))
    } else {
        (u64::MAX, u64::MAX)
    };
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
                left: u64::from(cfg.max_pending_drops).saturating_sub(pending_used),
            },
            per_day: Budget {
                cap: u64::from(cfg.drops_per_day),
                left: u64::from(cfg.drops_per_day).saturating_sub(today_used),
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
            drop: call.can_drop,
            sessions: false,
        },
        corpora,
        limits,
    );
    let served = served_verbs(call.can_drop, call.can_sessions);
    manifest.verbs.retain(|v| served.contains(&v.name.as_str()));
    if call.can_sessions {
        manifest = manifest.with_sessions(rt.cfg.session_projects());
    }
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
// Drops: submit, list, withdraw
// ---------------------------------------------------------------------------
//
// A drop is INERT: a file pair under `<state>/guest/drops/` that no search,
// recall, context, slate, dispatch or index path reads. Nothing a guest wrote
// (title, note, tags, body) reaches the acts ledger, the access log, a log
// line or an event. An access row carries the drop id and the byte count; an
// act carries the drop id, the sha256 and the byte count; nothing else.

fn drop_disabled(call: &Call<'_>, row: NewAccess) -> Done {
    call.refuse(row, Problem::new(Code::DropDisabled, None))
}

fn unavailable_done(call: &Call<'_>, row: NewAccess) -> Done {
    call.refuse(row, Problem::new(Code::Unavailable, None))
}

/// A JSON answer with a status other than 200.
fn json_status<T: Serialize>(status: StatusCode, view: &T) -> Reply {
    let mut r = Reply::json(view);
    if r.status == StatusCode::OK {
        r.status = status;
    }
    r
}

/// Is a `Content-Type` value `text/markdown` (parameters allowed)?
fn is_markdown_type(v: &str) -> bool {
    v.split(';')
        .next()
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("text/markdown"))
}

/// Why the body could not be had.
enum BodyError {
    TooLarge,
    Broken,
}

/// Buffer at most `max` bytes of `body`: the cap is enforced WHILE buffering
/// (a body of unknown length, or one that lies about it, stops here), never
/// by `Content-Length` alone.
async fn read_capped(body: Body, max: usize) -> Result<Vec<u8>, BodyError> {
    let mut stream = body.into_data_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| BodyError::Broken)?;
        if buf.len().saturating_add(chunk.len()) > max {
            return Err(BodyError::TooLarge);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// What a grant's drops add up to in `own` (its index entries) under the view
/// `d`: `(pending, filed in the last 24 h)`. An entry with no `drop-submitted`
/// act is not counted (a drop without its act does not exist).
fn usage_of(own: &[(String, IndexedDrop)], d: &Derived, now: i64) -> (u64, u64) {
    let mut pending = 0u64;
    let mut today = 0u64;
    for (id, ix) in own {
        let Some(st) = d.drops.get(id) else {
            continue;
        };
        if st.state == DropState::Pending {
            pending += 1;
        }
        if ix.created > now - DAY_SECS {
            today += 1;
        }
    }
    (pending, today)
}

/// What a grant's drops add up to: `(pending, filed in the last 24 h)`, read
/// from the in-memory index and the cached ledger view (no disk). `Err` when
/// the store or the ledger cannot be read.
fn drop_usage(rt: &GuestRuntime, grant: &str, now: i64) -> Result<(u64, u64), ()> {
    if rt.drops.is_err() {
        return Err(());
    }
    let d = rt.derived();
    if d.everything_paused.is_some() {
        return Err(());
    }
    let own = rt
        .drop_index
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .of_grant(grant);
    Ok(usage_of(&own, &d, now))
}

/// Remove both files of a drop whose act could not be written, and its index
/// entry. The store has no delete of a whole record, so the two paths are named
/// here (under the directory the store was opened with), behind the store's own
/// id check.
fn discard_drop(rt: &GuestRuntime, id: &str) {
    if !drops::id_ok(id) {
        return;
    }
    for ext in ["json", "md"] {
        let _ = std::fs::remove_file(rt.drops_dir.join(format!("{id}.{ext}")));
    }
    rt.drop_index
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
}

/// Did an append that FAILED land anyway? The ledger's own doc says an act
/// whose write succeeded and whose fsync did not must be assumed to have
/// happened or not; the answer is in the refreshed view.
#[derive(Debug, PartialEq, Eq)]
enum Landed {
    Yes,
    No,
    /// The view cannot be read: nobody can tell.
    Unknown,
}

/// Is `id` a drop of `view`? (a failed `drop-submitted` append)
fn submit_landed(view: &Derived, id: &str) -> Landed {
    if view.everything_paused.is_some() {
        Landed::Unknown
    } else if view.drops.contains_key(id) {
        Landed::Yes
    } else {
        Landed::No
    }
}

/// Is `id` withdrawn in `view`? (a failed `drop-withdrawn` append)
fn withdraw_landed(view: &Derived, id: &str) -> Landed {
    if view.everything_paused.is_some() {
        Landed::Unknown
    } else if view.drops.get(id).map(|s| s.state) == Some(DropState::Withdrawn) {
        Landed::Yes
    } else {
        Landed::No
    }
}

/// The act of `kind` for drop `id` as the ledger holds it now, to announce one
/// whose append reported a failure but landed. BLOCKING.
pub(crate) fn landed_act(rt: &GuestRuntime, kind: ActKind, id: &str) -> Option<Act> {
    let acts = rt.acts.as_ref().ok()?.read_all().ok()?;
    acts.into_iter()
        .rev()
        .find(|a| a.kind == kind && a.drop.as_deref() == Some(id))
}

/// How a submit ended, past validation.
enum Filed {
    New {
        meta: DropMeta,
        quota: DropQuota,
    },
    Duplicate {
        id: String,
        sha256: String,
        bytes: u64,
        quota: DropQuota,
    },
    Quota,
    /// The grant was paused (by the operator or a budget) while the call
    /// waited: the same view the append is conditioned on says so.
    Paused,
    Unavailable,
}

/// Steps (a)-(e) of the submit, BLOCKING, under `drops_lock`.
fn file_drop(
    state: &KbHandles,
    rt: &GuestRuntime,
    sub: &Submission,
    grant: &TokenRecord,
    net: &str,
    now: i64,
) -> Filed {
    file_drop_with(state, rt, sub, grant, net, now, &mut |_, _| {})
}

/// [`file_drop`] with a hook called right before each append attempt with the
/// attempt number and the new drop's id (a test seam: a unit test appends to
/// the ledger there to move the head, or writes the drop's act itself).
fn file_drop_with(
    state: &KbHandles,
    rt: &GuestRuntime,
    sub: &Submission,
    grant: &TokenRecord,
    net: &str,
    now: i64,
    before_append: &mut dyn FnMut(usize, &str),
) -> Filed {
    let Ok(store) = rt.drops.as_ref() else {
        return Filed::Unavailable;
    };
    let max_pending = u64::from(rt.cfg.max_pending_drops);
    let per_day = u64::from(rt.cfg.drops_per_day);
    for attempt in 0..ACT_TRIES {
        // (a) ONE view: its drop states, its pause marks, and its head is what
        // the append is conditioned on. The ledger file is never read here.
        let d = rt.derived();
        if d.everything_paused.is_some() {
            return Filed::Unavailable;
        }
        // A pause that landed after the call's pause check (while it waited
        // for a body or a lock) is decided on this same view.
        if d.is_paused(&grant.id) {
            return Filed::Paused;
        }
        let own = rt
            .drop_index
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .of_grant(&grant.id);
        let (pending_n, today) = usage_of(&own, &d, now);
        // (b) dedupe: the same body, still pending, is the same drop.
        let dup = own.iter().find(|(id, ix)| {
            ix.sha256 == sub.sha256
                && d.drops
                    .get(id)
                    .is_some_and(|s| s.state == DropState::Pending)
        });
        if let Some((id, ix)) = dup {
            return Filed::Duplicate {
                id: id.clone(),
                sha256: ix.sha256.clone(),
                bytes: ix.bytes,
                quota: DropQuota {
                    pending_left: max_pending.saturating_sub(pending_n),
                    today_left: per_day.saturating_sub(today),
                },
            };
        }
        // (c) quota.
        if pending_n >= max_pending || today >= per_day {
            return Filed::Quota;
        }
        // (d) the files, then the act that makes them a drop.
        let meta = match store.create(sub, &grant.id, &grant.label, net, now) {
            Ok(m) => m,
            Err(e) => {
                warn_limited(rt, "a drop could not be stored", &grant.id, &e);
                return Filed::Unavailable;
            }
        };
        rt.drop_index
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(&meta);
        let mut n = NewAct::new(now, ActKind::DropSubmitted, &grant.id, Via::Guest);
        n.grant = Some(grant.id.clone());
        n.drop = Some(meta.id.clone());
        n.sha256 = Some(meta.sha256.clone());
        n.bytes = Some(meta.bytes);
        before_append(attempt, &meta.id);
        let filed = |meta: DropMeta| Filed::New {
            quota: DropQuota {
                pending_left: max_pending.saturating_sub(pending_n + 1),
                today_left: per_day.saturating_sub(today + 1),
            },
            meta,
        };
        match rt.append_act_if(d.head, n) {
            Ok(act) => {
                // (e)
                on_act(state, &act);
                return filed(meta);
            }
            Err(Conflict::HeadMoved { .. }) => {
                // A drop without its act must not exist: take it back and
                // look again from (a).
                discard_drop(rt, &meta.id);
            }
            Err(Conflict::Failed(e)) => {
                warn_limited(rt, "a drop's act append reported a failure", &grant.id, &e);
                // The act may have landed anyway (written, fsync failed): the
                // refreshed view says. Discard ONLY when it is readable and
                // does not hold this drop; if it holds it the drop exists.
                match submit_landed(&rt.derived(), &meta.id) {
                    Landed::Yes => {
                        if let Some(act) = landed_act(rt, ActKind::DropSubmitted, &meta.id) {
                            on_act(state, &act);
                        }
                        return filed(meta);
                    }
                    Landed::No => {
                        discard_drop(rt, &meta.id);
                        return Filed::Unavailable;
                    }
                    // Unreadable: keep the files (the retention sweep removes
                    // them if the ledger never knew the drop).
                    Landed::Unknown => return Filed::Unavailable,
                }
            }
        }
    }
    Filed::Unavailable
}

/// `POST /g/v1/drops?title=&tags=&note=`. `None` means the grant was revoked
/// while the body arrived: the caller answers the one 401, with no row.
async fn drop_submit(call: &Call<'_>, body: Body) -> Option<Done> {
    let rt = call.rt;
    let row = call.row(Verb::Drop);
    // 1. the grant and the config both allow drops.
    if !call.can_drop {
        return Some(drop_disabled(call, row));
    }
    // 2. exactly `text/markdown`; there is no JSON-wrapped form.
    if !call.content_type.as_deref().is_some_and(is_markdown_type) {
        return Some(call.refuse(row, Problem::new(Code::BadRequest, None)));
    }
    // 3. size BEFORE reading: a declared length over the cap is refused
    // without a byte of the body being read.
    let max = rt.drop_caps.max_bytes;
    let too_large = || Problem::drop_refusal(&DropRefusal::TooLarge);
    if call.content_length.is_some_and(|n| n > max as u64) {
        return Some(call.refuse(row, too_large()));
    }
    // One timeout covers the WHOLE read, not each chunk.
    let read = tokio::time::timeout(rt.drop_body_timeout(), read_capped(body, max)).await;
    // The guest controlled how long that took: the grant may have been
    // revoked, paused or rewritten meanwhile. Decide again, from the record as
    // it is now; nothing computed before the wait is used past this line.
    let fresh = live_record(rt, call.hash, &call.rec.id).await?;
    if shutting_down(call.state) {
        return Some(unavailable_done(call, row));
    }
    if !can_drop(rt, &fresh) {
        return Some(drop_disabled(call, row));
    }
    let bytes = match read {
        // A call outlives its connection: a body whose connection closed early
        // can arrive as a clean, shorter stream. A declared length that the
        // buffered bytes do not match is a broken body, never a drop.
        Ok(Ok(b)) if call.content_length.is_some_and(|n| n != b.len() as u64) => {
            return Some(call.refuse(row, Problem::new(Code::BadRequest, None)))
        }
        Ok(Ok(b)) => b,
        Ok(Err(BodyError::TooLarge)) => return Some(call.refuse(row, too_large())),
        Ok(Err(BodyError::Broken)) | Err(_) => {
            return Some(call.refuse(row, Problem::new(Code::BadRequest, None)))
        }
    };
    // 4. the rules of a drop live in kb-core and run exactly once, here.
    let (title, tags, note) = (
        call.param("title").map(str::to_string),
        call.param("tags").map(str::to_string),
        call.param("note").map(str::to_string),
    );
    let caps = rt.drop_caps;
    let sub = match tokio::task::spawn_blocking(move || {
        drops::validate_submission(
            title.as_deref(),
            tags.as_deref(),
            note.as_deref(),
            &bytes,
            &caps,
        )
    })
    .await
    {
        Ok(Ok(s)) => s,
        Ok(Err(r)) => return Some(call.refuse(row, Problem::drop_refusal(&r))),
        Err(_) => return Some(unavailable_done(call, row)),
    };
    // 5. under the drops lock, on a blocking thread.
    let _drops = rt.drops_lock.lock().await;
    let st = Arc::clone(call.state);
    let (net, now) = (call.net.clone(), chrono::Utc::now().timestamp());
    let filed = tokio::task::spawn_blocking(move || {
        let rt = st.guest.runtime()?;
        Some(file_drop(&st, rt, &sub, &fresh, &net, now))
    })
    .await
    .ok()
    .flatten();
    let mut row = row;
    let (status, receipt) = match filed {
        Some(Filed::New { meta, quota }) => {
            row.doc = Some(meta.id.clone());
            row.doc_bytes = Some(meta.bytes);
            (
                StatusCode::CREATED,
                DropReceipt::new(&meta.id, &meta.sha256, meta.bytes, false, quota),
            )
        }
        Some(Filed::Duplicate {
            id,
            sha256,
            bytes,
            quota,
        }) => {
            row.doc = Some(id.clone());
            row.doc_bytes = Some(bytes);
            (
                StatusCode::OK,
                DropReceipt::new(&id, &sha256, bytes, true, quota),
            )
        }
        Some(Filed::Quota) => return Some(call.refuse(row, Problem::new(Code::DropQuota, None))),
        Some(Filed::Paused) => return Some(call.refuse(row, Problem::new(Code::Paused, None))),
        Some(Filed::Unavailable) | None => return Some(unavailable_done(call, row)),
    };
    Some(Done {
        reply: json_status(status, &receipt),
        row,
    })
}

/// The lowercase name of a drop state.
fn state_name(s: DropState) -> &'static str {
    match s {
        DropState::Pending => "pending",
        DropState::Promoted => "promoted",
        DropState::Rejected => "rejected",
        DropState::Withdrawn => "withdrawn",
    }
}

/// The caller's own drops, newest first, and the bodies of its rejected or
/// withdrawn drops decided more than 30 days ago deleted (the record stays).
/// Reads only the CALLER's meta files (which drops are its own comes from the
/// index). BLOCKING, under `drops_lock`.
fn own_drops(
    rt: &GuestRuntime,
    grant: &str,
    granted: &BTreeSet<String>,
    now: i64,
) -> Result<Vec<DropItem>, ()> {
    let store = rt.drops.as_ref().map_err(|_| ())?;
    let d = rt.derived();
    if d.everything_paused.is_some() {
        return Err(());
    }
    let mut own = rt
        .drop_index
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .of_grant(grant);
    own.sort_by(|(ia, a), (ib, b)| (b.created, ib).cmp(&(a.created, ia)));
    let mut items = Vec::new();
    for (id, _) in own {
        let Some(st) = d.drops.get(&id) else {
            continue;
        };
        let m = match store.meta(&id) {
            Ok(Some(m)) => m,
            Ok(None) => continue,
            Err(e) => {
                warn_limited(rt, "a drop record could not be read for the list", &id, &e);
                return Err(());
            }
        };
        let decided = st.decided.as_ref();
        if matches!(st.state, DropState::Rejected | DropState::Withdrawn)
            && decided.is_some_and(|x| x.at <= now - DROP_BODY_KEEP_SECS)
        {
            if let Err(e) = store.delete_body(&m.id) {
                tracing::debug!(target: "kb_server::guest", error = %e, "could not purge an old drop body");
            }
        }
        // Where it went is the guest's to know only when that corpus is in
        // its own EFFECTIVE grant; who decided never is.
        let promoted =
            st.promoted
                .as_ref()
                .and_then(|p| match (p.kb.as_deref(), p.id.as_deref()) {
                    (Some(kb), Some(id)) if granted.contains(kb) => Some(PromotedRef {
                        kb: kb.to_string(),
                        id: id.to_string(),
                    }),
                    _ => None,
                });
        items.push(DropItem {
            id: m.id,
            title: m.title,
            state: state_name(st.state).to_string(),
            created: m.created,
            decided_at: decided.map(|x| x.at),
            reason: (st.state == DropState::Rejected)
                .then(|| decided.and_then(|x| x.reason.clone()))
                .flatten(),
            promoted,
        });
    }
    Ok(items)
}

/// Does an `If-None-Match` value name `etag`?
fn etag_matches(header: &str, etag: &str) -> bool {
    header.split(',').any(|t| {
        let t = t.trim();
        t == "*" || t.strip_prefix("W/").unwrap_or(t) == etag
    })
}

/// `GET /g/v1/drops`.
async fn drops_list(call: &Call<'_>, grant: &[Granted<'_>]) -> Done {
    let rt = call.rt;
    let row = call.row(Verb::Drops);
    if !call.can_drop {
        return drop_disabled(call, row);
    }
    let names: BTreeSet<String> = grant.iter().map(|g| g.name.clone()).collect();
    let _drops = rt.drops_lock.lock().await;
    let st = Arc::clone(call.state);
    let (id, now) = (call.rec.id.clone(), call.now);
    let items = tokio::task::spawn_blocking(move || {
        let rt = st.guest.runtime().ok_or(())?;
        own_drops(rt, &id, &names, now)
    })
    .await;
    let Ok(Ok(items)) = items else {
        return unavailable_done(call, row);
    };
    let view = DropsView::new(items);
    let Ok(body) = serde_json::to_vec(&view) else {
        return unavailable_done(call, row);
    };
    let etag = format!("\"{}\"", hex::encode(Sha256::digest(&body)));
    if call
        .if_none_match
        .as_deref()
        .is_some_and(|h| etag_matches(h, &etag))
    {
        return Done {
            reply: Reply {
                status: StatusCode::NOT_MODIFIED,
                content_type: "application/json",
                headers: vec![("etag", etag)],
                body: Vec::new(),
                code: None,
            },
            row,
        };
    }
    Done {
        reply: Reply {
            status: StatusCode::OK,
            content_type: "application/json",
            headers: vec![("etag", etag)],
            body,
            code: None,
        },
        row,
    }
}

/// How a withdraw ended.
enum Withdrew {
    Done,
    NotFound,
    /// The grant was paused while the call waited.
    Paused,
    Unavailable,
}

/// The withdraw proper, BLOCKING, under `drops_lock`.
fn withdraw_drop(
    state: &KbHandles,
    rt: &GuestRuntime,
    grant: &str,
    id: &str,
    now: i64,
    dirs: &[CaptureDir],
) -> Withdrew {
    if rt.drops.is_err() {
        return Withdrew::Unavailable;
    }
    for _ in 0..ACT_TRIES {
        let d = rt.derived();
        if d.everything_paused.is_some() {
            return Withdrew::Unavailable;
        }
        // The pause is decided on the view the append is conditioned on.
        if d.is_paused(grant) {
            return Withdrew::Paused;
        }
        let owner = rt
            .drop_index
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|ix| ix.grant);
        // Bad shape, another grant's, unknown and already decided are ONE answer.
        if owner.as_deref() != Some(grant)
            || d.drops.get(id).map(|s| s.state) != Some(DropState::Pending)
        {
            return Withdrew::NotFound;
        }
        // An unfinished promote left this drop's text in a corpus: ending the
        // drop would leave that file with nobody to look at it. The guest is
        // told nothing about the corpus: it is `unavailable`, and the operator
        // sees the file on the drop's own page.
        if unfinished_promote(dirs, id, None).is_some() {
            return Withdrew::Unavailable;
        }
        let mut n = NewAct::new(now, ActKind::DropWithdrawn, grant, Via::Guest);
        n.grant = Some(grant.to_string());
        n.drop = Some(id.to_string());
        match rt.append_act_if(d.head, n) {
            Ok(act) => {
                on_act(state, &act);
                return Withdrew::Done;
            }
            // A row landed since: look at the state again.
            Err(Conflict::HeadMoved { .. }) => {}
            Err(Conflict::Failed(e)) => {
                warn_limited(rt, "a withdraw's act append reported a failure", grant, &e);
                // It may have landed anyway: answer from what the ledger says.
                return match withdraw_landed(&rt.derived(), id) {
                    Landed::Yes => {
                        if let Some(act) = landed_act(rt, ActKind::DropWithdrawn, id) {
                            on_act(state, &act);
                        }
                        Withdrew::Done
                    }
                    Landed::No | Landed::Unknown => Withdrew::Unavailable,
                };
            }
        }
    }
    Withdrew::Unavailable
}

/// `DELETE /g/v1/drops/{id}`.
async fn withdraw(call: &Call<'_>, id: &str) -> Done {
    let rt = call.rt;
    let mut row = call.row(Verb::Withdraw);
    if !call.can_drop {
        return drop_disabled(call, row);
    }
    let not_found = || Problem::new(Code::NotFound, None);
    if !drops::id_ok(id) {
        return call.refuse(row, not_found());
    }
    let _drops = rt.drops_lock.lock().await;
    // After the lock: where an unfinished promote may have left a file.
    let dirs = capture_dirs(call.state).await;
    let st = Arc::clone(call.state);
    let (grant, did, now) = (call.rec.id.clone(), id.to_string(), call.now);
    let out = tokio::task::spawn_blocking(move || {
        let rt = st.guest.runtime()?;
        Some(withdraw_drop(&st, rt, &grant, &did, now, &dirs))
    })
    .await
    .ok()
    .flatten();
    match out {
        Some(Withdrew::Done) => {
            row.doc = Some(id.to_string());
            Done {
                reply: Reply::json(&Withdrawn::new(id)),
                row,
            }
        }
        Some(Withdrew::NotFound) => call.refuse(row, not_found()),
        Some(Withdrew::Paused) => call.refuse(row, Problem::new(Code::Paused, None)),
        Some(Withdrew::Unavailable) | None => unavailable_done(call, row),
    }
}

// ---------------------------------------------------------------------------
// The retention sweep
// ---------------------------------------------------------------------------

/// What one sweep removed.
#[derive(Debug, Default, PartialEq, Eq)]
struct Swept {
    /// Bodies of rejected or withdrawn drops decided more than 30 days ago, and
    /// of promoted drops whose body was left behind.
    bodies: usize,
    /// Temp files, bodies with no readable record and records that do not
    /// parse, once older than the grace period: what can never become a drop.
    orphans: usize,
    /// Complete drops (a record that parses) the ledger says nothing about.
    /// KEPT, never removed, and reported in one WARN: a ledger that came back
    /// shorter (a damaged file moved aside, an older copy restored) must not
    /// cost the guests their drops.
    unrecorded: usize,
}

/// Retention does not depend on the guest: for EVERY drop of any grant (live,
/// expired or revoked) delete the body when it is rejected or withdrawn and was
/// decided more than 30 days ago, or when it is promoted (the act is in the
/// ledger: the body a failed delete left behind has no reader); remove what can
/// never become a drop (temp files, a body with no record, a record that does
/// not parse) once it is older than the grace period. A pending drop is never
/// touched (and no RECORD ever is), and a complete drop (a record that parses)
/// the ledger knows nothing about is KEPT: the sweep counts it and says so in one WARN. Does nothing while the ledger
/// cannot be read (it cannot say what is unknown to it).
/// BLOCKING; the caller holds `drops_lock` (so no create is in flight).
fn sweep_blocking(rt: &GuestRuntime, now: i64) -> Option<Swept> {
    let store = rt.drops.as_ref().ok()?;
    let d = rt.derived();
    if d.everything_paused.is_some() {
        return None;
    }
    let mut out = Swept::default();
    for (id, st) in &d.drops {
        if !drops::id_ok(id) {
            continue;
        }
        // A PROMOTED drop's body has no reader left (its text is in the corpus
        // and its act is in the ledger): one that is still on disk (the
        // promote's own delete failed) goes at once. A rejected or withdrawn
        // body goes 30 days after the decision. Pending drops are never touched.
        let old = match st.state {
            DropState::Promoted => true,
            DropState::Rejected | DropState::Withdrawn => st
                .decided
                .as_ref()
                .is_some_and(|x| x.at <= now - DROP_BODY_KEEP_SECS),
            DropState::Pending => false,
        };
        if !old || !rt.drops_dir.join(format!("{id}.md")).exists() {
            continue;
        }
        match store.delete_body(id) {
            Ok(()) => out.bodies += 1,
            Err(e) => {
                tracing::warn!(target: "kb_server::guest", error = %e, "the sweep could not delete an old drop body");
            }
        }
    }
    let rd = match std::fs::read_dir(&rt.drops_dir) {
        Ok(rd) => rd,
        Err(e) => {
            tracing::warn!(target: "kb_server::guest", error = %e, "the sweep could not list the drop store");
            return Some(out);
        }
    };
    let mut unrecorded: BTreeSet<String> = BTreeSet::new();
    for ent in rd.flatten() {
        let name = ent.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        // `.<name>.<hex>.tmp` is what an interrupted atomic write leaves.
        let stem = name
            .rsplit_once('.')
            .filter(|(id, ext)| matches!(*ext, "json" | "md") && drops::id_ok(id))
            .map(|(id, _)| id);
        let garbage = if name.starts_with('.') && name.ends_with(".tmp") {
            true
        } else if let Some(id) = stem.filter(|id| !d.drops.contains_key(*id)) {
            // Unknown to the ledger. A record that parses is a complete drop
            // whose act this ledger lost: kept. Anything else can never become
            // one.
            match store.meta(id) {
                Ok(Some(_)) => {
                    unrecorded.insert(id.to_string());
                    false
                }
                Ok(None) => true,
                Err(e) => {
                    warn_limited(rt, "the sweep could not read a drop record", id, &e);
                    false
                }
            }
        } else {
            false
        };
        if !garbage {
            continue;
        }
        let aged = ent
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|t| i64::try_from(t.as_secs()).unwrap_or(i64::MAX))
            .is_some_and(|m| m <= now - ORPHAN_GRACE_SECS);
        if !aged {
            continue;
        }
        match std::fs::remove_file(ent.path()) {
            Ok(()) => {
                out.orphans += 1;
                if let Some(id) = stem {
                    rt.drop_index
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(id);
                }
            }
            Err(e) => {
                tracing::warn!(target: "kb_server::guest", error = %e, "the sweep could not remove a stray drop file");
            }
        }
    }
    out.unrecorded = unrecorded.len();
    if !unrecorded.is_empty() {
        let ids: Vec<&str> = unrecorded.iter().map(String::as_str).take(5).collect();
        tracing::warn!(
            target: "kb_server::guest",
            count = unrecorded.len(),
            ids = %ids.join(","),
            "complete drops the acts ledger knows nothing about were kept (a ledger restored or moved aside?)"
        );
    }
    Some(out)
}

/// When the retention sweep last RAN. `None` until one has.
#[derive(Debug, Default)]
struct SweepClock {
    last: Option<Instant>,
}

impl SweepClock {
    /// Is a sweep due at `now`? The first is due at once (boot), then one every
    /// [`SWEEP_EVERY`].
    fn due(&self, now: Instant) -> bool {
        self.last
            .is_none_or(|t| now.saturating_duration_since(t) >= SWEEP_EVERY)
    }
}

/// One ticker step of the retention sweep: sweep when due, and stamp the clock
/// ONLY when a sweep actually ran (an unreadable ledger or drop store is
/// retried on the next tick, not an hour from now). `true` when it ran.
async fn sweep_tick(
    rt: &Arc<GuestRuntime>,
    clock: &mut SweepClock,
    now: Instant,
    wall: i64,
) -> bool {
    if !clock.due(now) {
        return false;
    }
    if sweep_drops(rt, wall).await.is_none() {
        return false;
    }
    clock.last = Some(now);
    true
}

/// Put back every drop the ledger knows that has no index entry and whose
/// record reads (an entry lost to a call admitted by a replaced runtime, or a
/// record that was unreadable at boot). BLOCKING; the caller holds
/// `drops_lock`. Returns how many entries were added.
fn heal_blocking(rt: &GuestRuntime) -> usize {
    let Ok(store) = rt.drops.as_ref() else {
        return 0;
    };
    let d = rt.derived();
    if d.everything_paused.is_some() {
        return 0;
    }
    let missing = unindexed(rt, &d);
    let mut healed = 0;
    for id in missing {
        match store.meta(&id) {
            Ok(Some(m)) => {
                rt.drop_index
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(&m);
                healed += 1;
            }
            Ok(None) => {}
            // A drop id is not guest text.
            Err(e) => warn_limited(rt, "a drop record could not be read to index it", &id, &e),
        }
    }
    healed
}

/// The ids of `d`'s drops that the index does not hold.
fn unindexed(rt: &GuestRuntime, d: &Derived) -> Vec<String> {
    let ix = rt.drop_index.lock().unwrap_or_else(|e| e.into_inner());
    d.drops
        .keys()
        .filter(|id| drops::id_ok(id) && !ix.contains(id))
        .cloned()
        .collect()
}

/// Heal the drop index under `drops_lock` (never a grant lock). Takes the lock
/// only when the cheap in-memory comparison finds something missing.
async fn heal_drops(rt: &Arc<GuestRuntime>) -> usize {
    if rt.drops.is_err() {
        return 0;
    }
    {
        let d = rt.derived();
        if d.everything_paused.is_some() || unindexed(rt, &d).is_empty() {
            return 0;
        }
    }
    let _drops = rt.drops_lock.lock().await;
    let rt = Arc::clone(rt);
    tokio::task::spawn_blocking(move || heal_blocking(&rt))
        .await
        .unwrap_or(0)
}

/// Run one sweep under `drops_lock` on a blocking thread. Takes no grant lock.
async fn sweep_drops(rt: &Arc<GuestRuntime>, now: i64) -> Option<Swept> {
    let _drops = rt.drops_lock.lock().await;
    let rt = Arc::clone(rt);
    let swept = tokio::task::spawn_blocking(move || sweep_blocking(&rt, now))
        .await
        .ok()
        .flatten();
    if let Some(s) = &swept {
        if s.bodies + s.orphans > 0 {
            tracing::info!(target: "kb_server::guest", bodies = s.bodies, orphans = s.orphans, "the drop retention sweep removed files");
        }
    }
    swept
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
    /// Absent in a row written before the flag existed: reads as `false`.
    sessions: bool,
    expires: i64,
}

/// Normalised exactly as the ledger stores a row, so a baseline read back from
/// the ledger compares equal to the record it came from.
fn fields_of(r: &TokenRecord) -> Fields {
    Fields {
        label: clean_field(&r.label, 64),
        kbs: r.kbs.iter().map(|k| clean_field(k, 128)).collect(),
        drop: r.drop,
        sessions: r.sessions,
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
                        sessions: a.sessions_flag.unwrap_or(false),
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
            // Written only when set, so a grant without the flag keeps its
            // rows byte-identical to the ones written before it existed.
            n.sessions_flag = f.sessions.then_some(true);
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
    // The drop index heals itself, on every tick, under `drops_lock` alone.
    heal_drops(rt).await;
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

/// Start the guest surface's two background tasks: the 5 s store ticker (the
/// token-store diff, the drop-index heal on every tick and the retention sweep
/// at boot and then hourly; each of the three takes `drops_lock` alone) and
/// the 1 s access-log fsync. Both do nothing when the runtime is not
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
        let mut clock = SweepClock::default();
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = ticker.tick() => {}
            }
            // The first tick fires at once: the retention sweep runs at boot,
            // then at a slow cadence (not every tick).
            if let Some(rt) = st.guest.runtime() {
                sweep_tick(
                    rt,
                    &mut clock,
                    Instant::now(),
                    chrono::Utc::now().timestamp(),
                )
                .await;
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
            "/g/v1/zzz",
        ] {
            assert_eq!(parse_route(&get, p), Route::Unknown, "{p}");
        }
        for m in [Method::HEAD, Method::POST, Method::DELETE, Method::PUT] {
            assert_eq!(parse_route(&m, "/g/v1/"), Route::Unknown, "{m}");
        }
    }

    #[test]
    fn the_three_drop_calls_each_have_exactly_one_method_and_path() {
        assert_eq!(parse_route(&Method::POST, "/g/v1/drops"), Route::DropSubmit);
        assert_eq!(parse_route(&Method::GET, "/g/v1/drops"), Route::DropsList);
        assert_eq!(
            parse_route(&Method::DELETE, "/g/v1/drops/d-0a1b2c3d"),
            Route::Withdraw("d-0a1b2c3d".into())
        );
        for (m, p) in [
            (Method::POST, "/g/v1/drops/"),
            (Method::POST, "/g/v1/drops/d-0a1b2c3d"),
            (Method::POST, "/g/v1/"),
            (Method::GET, "/g/v1/drops/"),
            (Method::GET, "/g/v1/drops/d-0a1b2c3d"),
            (Method::DELETE, "/g/v1/drops"),
            (Method::DELETE, "/g/v1/drops/"),
            (Method::DELETE, "/g/v1/drops/a/b"),
            (Method::PUT, "/g/v1/drops"),
            (Method::HEAD, "/g/v1/drops"),
            (Method::PATCH, "/g/v1/drops/d-0a1b2c3d"),
        ] {
            assert_eq!(parse_route(&m, p), Route::Unknown, "{m} {p}");
        }
    }

    #[test]
    fn only_a_text_markdown_content_type_is_a_markdown_body() {
        for ok in [
            "text/markdown",
            "Text/Markdown",
            " text/markdown ; charset=utf-8",
        ] {
            assert!(is_markdown_type(ok), "{ok}");
        }
        for bad in [
            "",
            "text/plain",
            "application/json",
            "text/markdownx",
            "text/x-markdown",
        ] {
            assert!(!is_markdown_type(bad), "{bad}");
        }
    }

    #[test]
    fn an_if_none_match_list_names_the_etag_exactly_or_by_weak_form() {
        assert!(etag_matches("\"a\"", "\"a\""));
        assert!(etag_matches("W/\"a\"", "\"a\""));
        assert!(etag_matches("\"b\", \"a\"", "\"a\""));
        assert!(etag_matches("*", "\"a\""));
        assert!(!etag_matches("\"b\"", "\"a\""));
        assert!(!etag_matches("", "\"a\""));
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
            sessions_flag: None,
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
        stored.sessions_flag = appeared.sessions_flag;
        stored.expires = appeared.expires;
        let known = known_from_acts(&[stored]);
        assert!(
            plan(&known, std::slice::from_ref(&a), 6).is_empty(),
            "a restart must not re-announce an unchanged grant"
        );
    }

    #[test]
    fn a_grant_row_written_before_the_sessions_flag_existed_changes_nothing() {
        // The ledger holds a row with no `sessions_flag`; the record has none
        // either (`sessions: false`): that is NOT a change.
        let a = rec("aaaaaaaa", "Muse", &["notes"], false);
        let mut old = act(1, 5, ActKind::GrantAppeared, "aaaaaaaa");
        old.label = Some("Muse".into());
        old.kbs = Some(vec!["notes".into()]);
        old.drop_flag = Some(false);
        old.expires = Some(a.expires);
        assert!(old.sessions_flag.is_none());
        let known = known_from_acts(&[old.clone()]);
        assert!(
            plan(&known, std::slice::from_ref(&a), 6).is_empty(),
            "an old row must not produce a grant-changed act by itself"
        );
        // Turning the flag on IS a change, and the act carries it.
        let mut on = a.clone();
        on.sessions = true;
        let p = plan(&known, std::slice::from_ref(&on), 7);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].kind, ActKind::GrantChanged);
        assert_eq!(p[0].sessions_flag, Some(true));
        // ...and a ledger row that carries it is the baseline for the next
        // tick: no second act.
        let mut changed = act(2, 7, ActKind::GrantChanged, "aaaaaaaa");
        changed.label = Some("Muse".into());
        changed.kbs = Some(vec!["notes".into()]);
        changed.drop_flag = Some(false);
        changed.sessions_flag = Some(true);
        changed.expires = Some(on.expires);
        let known = known_from_acts(&[old, changed]);
        assert!(plan(&known, std::slice::from_ref(&on), 8).is_empty());
        // Turning it off again is a change too.
        let p = plan(&known, std::slice::from_ref(&a), 9);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].kind, ActKind::GrantChanged);
        assert_eq!(p[0].sessions_flag, None);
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
    /// revokes it answers the one 401, with no row. Delete the `live_record`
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
        let p = unknown_verb_problem(false, false);
        assert_eq!(
            p.verbs,
            Some(vec!["identity", "search", "list", "read"]),
            "a grant that cannot drop is not told about the drop calls"
        );
        assert_eq!(unknown_verb_problem(true, false).verbs.unwrap().len(), 7);
        assert_eq!(
            unknown_verb_problem(false, true).verbs,
            Some(vec![
                "identity", "search", "list", "read", "sessions", "session"
            ]),
            "the session calls are listed only for a key that has them"
        );
        assert_eq!(unknown_verb_problem(true, true).verbs.unwrap().len(), 9);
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

    // ----- GHOST2R: the review round -----

    use axum::body::Bytes;
    use kb_core::guest::acts::DropStatus;
    use std::path::PathBuf;

    type BodyTx = tokio::sync::mpsc::UnboundedSender<Result<Bytes, std::io::Error>>;

    /// A request body the test feeds by hand: the call sees a body that is
    /// still arriving until the sender is dropped.
    fn chan_body() -> (BodyTx, Body) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let stream = futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });
        (tx, Body::from_stream(stream))
    }

    fn drop_handles(tmp: &Path, extra: &str) -> Arc<KbHandles> {
        let h = handles(tmp, &format!("drops = true\n{extra}"));
        assert!(rebuild_budget(h.guest.runtime().unwrap()));
        h
    }

    /// A live guest token (written to the store; create every token BEFORE the
    /// first call, the store caches its listing for a few seconds).
    fn grant_token(rt: &GuestRuntime, drop_right: bool) -> (String, TokenRecord) {
        let now = chrono::Utc::now().timestamp();
        let (token, rec) = reader_tokens::issue(
            &reader_tokens::GUEST,
            "t",
            vec!["nowhere".to_string()],
            now - 10,
            now + 10_000,
            drop_right,
        )
        .unwrap();
        reader_tokens::write_record(rt.store.dir(), &rec).unwrap();
        (token, rec)
    }

    fn submit_req(token: &str, query: &str, len: usize, body: Body) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(format!("/g/v1/drops{query}"))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "text/markdown")
            .header("content-length", len.to_string())
            .body(body)
            .unwrap()
    }

    fn full_submit(token: &str, query: &str, md: &str) -> Request<Body> {
        submit_req(token, query, md.len(), Body::from(md.to_string()))
    }

    fn get_req(token: &str, path: &str) -> Request<Body> {
        Request::builder()
            .method("GET")
            .uri(path)
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    }

    async fn answer(resp: Response<Body>) -> (u16, serde_json::Value) {
        let status = resp.status().as_u16();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    fn access_log(rt: &GuestRuntime) -> Vec<AccessRow> {
        rt.access.as_ref().unwrap().scan_since(0).unwrap()
    }

    fn drop_file_names(rt: &GuestRuntime) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&rt.drops_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn pause_grant(rt: &GuestRuntime, grant: &str) {
        let mut n = NewAct::new(
            chrono::Utc::now().timestamp(),
            ActKind::Paused,
            "op",
            Via::Api,
        );
        n.grant = Some(grant.to_string());
        n.why = Some("test".to_string());
        rt.append_act(n).unwrap();
    }

    /// D1: a client that stops waiting does not stop its call. The call is
    /// abandoned while its body is still arriving; it still files the drop,
    /// stores its row, and keeps the grant's lock until it has: a second call
    /// queues behind it instead of running beside it. Run the call inline in
    /// `serve` again (no task) and the abandoned future takes the call, the
    /// lock and the row with it: the second call finishes at once.
    #[tokio::test]
    async fn a_call_whose_client_hangs_up_runs_to_its_end_and_holds_the_lock_until_its_row_is_stored(
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, _) = grant_token(rt, true);
        let md = b"# Held\n\nbody\n";
        let (tx, body) = chan_body();
        tx.send(Ok(Bytes::from_static(&md[..4]))).unwrap();
        let abandoned = serve(&h, submit_req(&token, "", md.len(), body));
        assert!(
            tokio::time::timeout(Duration::from_millis(300), abandoned)
                .await
                .is_err(),
            "the body has not arrived: the call is still running"
        );
        let second = tokio::spawn({
            let (h, t) = (Arc::clone(&h), token.clone());
            async move { serve(&h, get_req(&t, "/g/v1/")).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            !second.is_finished(),
            "a call that started while another held the grant's lock ran beside it"
        );
        tx.send(Ok(Bytes::from_static(&md[4..]))).unwrap();
        drop(tx);
        let r = tokio::time::timeout(Duration::from_secs(5), second)
            .await
            .expect("the second call runs once the first has stored its row")
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let rows = access_log(rt);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(
            matches!(rows[0].verb, Verb::Drop) && rows[0].status == 201,
            "{rows:?}"
        );
        assert!(matches!(rows[1].verb, Verb::Identity) && rows[1].status == 200);
        assert_eq!(kinds(rt, ActKind::DropSubmitted), 1);
        assert_eq!(drop_file_names(rt).len(), 2);
    }

    /// D1: a client that disappears with half a body still gets its call
    /// finished: the broken body is a `bad-request` with its row, and the
    /// grant's lock is free for the next call.
    #[tokio::test]
    async fn a_client_that_vanishes_mid_body_leaves_its_row_and_frees_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, _) = grant_token(rt, true);
        let (tx, body) = chan_body();
        tx.send(Ok(Bytes::from_static(b"# Half"))).unwrap();
        let abandoned = serve(&h, submit_req(&token, "", 100, body));
        assert!(tokio::time::timeout(Duration::from_millis(200), abandoned)
            .await
            .is_err());
        tx.send(Err(std::io::Error::other("connection reset")))
            .unwrap();
        drop(tx);
        let next =
            tokio::time::timeout(Duration::from_secs(5), serve(&h, get_req(&token, "/g/v1/")))
                .await
                .expect("the grant's next call is served");
        assert_eq!(next.status(), StatusCode::OK);
        let rows = access_log(rt);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(
            matches!(rows[0].verb, Verb::Drop) && rows[0].status == 400,
            "{rows:?}"
        );
        assert_eq!(rows[0].code.as_deref(), Some("bad-request"));
        assert!(drop_file_names(rt).is_empty());
    }

    /// D2: a pause that lands while the body is arriving is honoured: the
    /// ledger says `paused` before the `drop-submitted` act can be appended.
    /// Remove the pause check in `file_drop` and the drop is filed (201).
    #[tokio::test]
    async fn a_pause_that_lands_during_the_body_read_files_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, rec) = grant_token(rt, true);
        let md = b"# Late pause\n\nbody\n";
        let (tx, body) = chan_body();
        tx.send(Ok(Bytes::from_static(&md[..5]))).unwrap();
        let call = tokio::spawn({
            let h = Arc::clone(&h);
            let req = submit_req(&token, "", md.len(), body);
            async move { serve(&h, req).await }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        pause_grant(rt, &rec.id);
        tx.send(Ok(Bytes::from_static(&md[5..]))).unwrap();
        drop(tx);
        let (status, v) = answer(call.await.unwrap()).await;
        assert_eq!((status, v["code"].as_str()), (403, Some("paused")), "{v}");
        assert!(drop_file_names(rt).is_empty());
        assert_eq!(kinds(rt, ActKind::DropSubmitted), 0);
        let rows = access_log(rt);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].code.as_deref(), Some("paused"));
    }

    /// D2: a pause also stops a WITHDRAW that was queued past its check (the
    /// pause is decided on the view the append is conditioned on).
    #[tokio::test]
    async fn a_withdraw_and_a_submit_decide_the_pause_on_the_view_their_append_uses() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        let meta = plant(rt, "aaaaaaaa", "Mine", now, true);
        let (_, rec) = grant_token(rt, true);
        let mut rec = rec;
        rec.id = "aaaaaaaa".to_string();
        pause_grant(rt, "aaaaaaaa");
        assert!(matches!(
            withdraw_drop(&h, rt, "aaaaaaaa", &meta.id, now, &[]),
            Withdrew::Paused
        ));
        let sub =
            drops::validate_submission(Some("T"), None, None, b"# T\n", &rt.drop_caps).unwrap();
        assert!(matches!(
            file_drop(&h, rt, &sub, &rec, "n", now),
            Filed::Paused
        ));
        assert_eq!(kinds(rt, ActKind::DropWithdrawn), 0);
    }

    /// D2: a revocation during the body read is the one 401, with no row and
    /// no drop. Remove the liveness re-check after the body and it is filed.
    #[tokio::test]
    async fn a_revocation_during_the_body_read_is_the_one_401_and_files_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, rec) = grant_token(rt, true);
        let md = b"# Revoked\n\nbody\n";
        let (tx, body) = chan_body();
        tx.send(Ok(Bytes::from_static(&md[..4]))).unwrap();
        let call = tokio::spawn({
            let h = Arc::clone(&h);
            let req = submit_req(&token, "", md.len(), body);
            async move { serve(&h, req).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut dead = rec.clone();
        dead.revoked = true;
        dead.revoked_at = Some(chrono::Utc::now().timestamp());
        reader_tokens::write_record(rt.store.dir(), &dead).unwrap();
        // The store re-reads its directory at most every RECHECK.
        tokio::time::sleep(reader_tokens::RECHECK + Duration::from_secs(1)).await;
        tx.send(Ok(Bytes::from_static(&md[4..]))).unwrap();
        drop(tx);
        let r = call.await.unwrap();
        let (a, b) = (r, unauthorized());
        assert_eq!(a.status(), b.status());
        assert_eq!(a.headers(), b.headers());
        let bytes = axum::body::to_bytes(a.into_body(), 1 << 20).await.unwrap();
        assert!(bytes.is_empty());
        assert!(access_log(rt).is_empty(), "a revoked call leaves no row");
        assert!(drop_file_names(rt).is_empty());
        assert_eq!(kinds(rt, ActKind::DropSubmitted), 0);
    }

    /// D2: a SUBMIT queued behind the grant's lock answers `drop-disabled` once
    /// the operator removes the drop right. Its own re-check after the body would
    /// answer that even on the pre-wait record, so this test does not pin the
    /// rebuild after the lock: the queued list and corpus calls of
    /// `queued_calls_run_with_the_record_as_it_is_after_the_wait` do.
    #[tokio::test]
    async fn a_record_rewritten_while_a_call_waits_behind_the_lock_is_the_record_it_runs_with() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, rec) = grant_token(rt, true);
        let lock = rt.grant_lock(&rec.id);
        let held = lock.lock().await;
        let call = tokio::spawn({
            let h = Arc::clone(&h);
            let req = full_submit(&token, "", "# Queued\n\nbody\n");
            async move { serve(&h, req).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut rewritten = rec.clone();
        rewritten.drop = false;
        reader_tokens::write_record(rt.store.dir(), &rewritten).unwrap();
        tokio::time::sleep(reader_tokens::RECHECK + Duration::from_secs(1)).await;
        drop(held);
        let (status, v) = answer(call.await.unwrap()).await;
        assert_eq!(
            (status, v["code"].as_str()),
            (403, Some("drop-disabled")),
            "{v}"
        );
        assert!(drop_file_names(rt).is_empty());
        let rows = access_log(rt);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].code.as_deref(), Some("drop-disabled"));
    }

    /// D2: waiting for the grant's lock is bounded: past the bound the call
    /// answers `unavailable`, with its row. Remove the timeout around the lock
    /// and the call waits for as long as the holder does (the test's own
    /// timeout fires).
    #[tokio::test]
    async fn waiting_for_the_grants_lock_is_bounded_and_answers_unavailable_with_a_row() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, rec) = grant_token(rt, true);
        rt.grant_lock_wait_ms.store(200, Ordering::Relaxed);
        let lock = rt.grant_lock(&rec.id);
        let _held = lock.lock().await;
        let resp =
            tokio::time::timeout(Duration::from_secs(3), serve(&h, get_req(&token, "/g/v1/")))
                .await
                .expect("the wait for the lock is bounded");
        let (status, v) = answer(resp).await;
        assert_eq!(
            (status, v["code"].as_str()),
            (503, Some("unavailable")),
            "{v}"
        );
        let rows = access_log(rt);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(matches!(rows[0].verb, Verb::Identity) && rows[0].status == 503);
    }

    /// D8: ONE timeout covers the whole body read. A client that sends a byte
    /// every 100 ms never finishes, and is answered at the deadline. Move the
    /// timeout onto each chunk and the call never ends.
    #[tokio::test]
    async fn one_timeout_covers_the_whole_body_not_each_chunk() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, _) = grant_token(rt, true);
        rt.drop_body_timeout_ms.store(500, Ordering::Relaxed);
        let (tx, body) = chan_body();
        let feeder = tokio::spawn(async move {
            while tx.send(Ok(Bytes::from_static(b"x"))).is_ok() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        let started = Instant::now();
        let resp = tokio::time::timeout(
            Duration::from_secs(5),
            serve(&h, submit_req(&token, "", 1000, body)),
        )
        .await
        .expect("the answer comes at the deadline of the whole read");
        feeder.abort();
        let (status, v) = answer(resp).await;
        assert_eq!(
            (status, v["code"].as_str()),
            (400, Some("bad-request")),
            "{v}"
        );
        assert!(
            started.elapsed() >= Duration::from_millis(450),
            "{:?}",
            started.elapsed()
        );
        assert!(drop_file_names(rt).is_empty());
    }

    /// D8: a paused grant is answered `paused` BEFORE any body byte is read,
    /// whatever `Content-Length` it claims. Move the pause check after the body
    /// read and this call waits for a body that never comes.
    #[tokio::test]
    async fn a_paused_grant_with_a_lying_content_length_answers_paused_without_reading() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, rec) = grant_token(rt, true);
        pause_grant(rt, &rec.id);
        let (_tx, body) = chan_body();
        let resp = tokio::time::timeout(
            Duration::from_secs(2),
            serve(&h, submit_req(&token, "", 100, body)),
        )
        .await
        .expect("a paused grant's submit does not wait for its body");
        let (status, v) = answer(resp).await;
        assert_eq!((status, v["code"].as_str()), (403, Some("paused")), "{v}");
        assert_eq!(access_log(rt).len(), 1);
    }

    /// Plant a drop as if filed at `created` by `grant`: its files, its index
    /// entry and (when `with_act`) its `drop-submitted` act.
    fn plant(
        rt: &GuestRuntime,
        grant: &str,
        title: &str,
        created: i64,
        with_act: bool,
    ) -> DropMeta {
        let sub = drops::validate_submission(
            Some(title),
            None,
            None,
            format!("# {title}\n\nbody of {title}\n").as_bytes(),
            &rt.drop_caps,
        )
        .unwrap();
        let meta = rt
            .drops
            .as_ref()
            .unwrap()
            .create(&sub, grant, "label", "net", created)
            .unwrap();
        rt.drop_index.lock().unwrap().insert(&meta);
        if with_act {
            let mut n = NewAct::new(created, ActKind::DropSubmitted, grant, Via::Guest);
            n.grant = Some(grant.to_string());
            n.drop = Some(meta.id.clone());
            rt.append_act(n).unwrap();
        }
        meta
    }

    fn decide(rt: &GuestRuntime, kind: ActKind, grant: &str, id: &str, at: i64) {
        let mut n = NewAct::new(at, kind, "op", Via::Api);
        n.grant = Some(grant.to_string());
        n.drop = Some(id.to_string());
        rt.append_act(n).unwrap();
    }

    fn age(path: &Path, secs: u64) {
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(secs))
            .unwrap();
    }

    fn body_of(rt: &GuestRuntime, id: &str) -> PathBuf {
        rt.drops_dir.join(format!("{id}.md"))
    }

    /// D3: retention does not depend on the guest. The grant here has no token
    /// at all (a revoked or expired one) and never lists. A body decided more
    /// than 30 days ago is deleted, the record stays; a pending and a
    /// recently decided drop keep theirs (a promoted drop's body is the
    /// subject of its own test below: GAPI2R reversed the old "kept"); what
    /// can never become a drop
    /// (an old body with no record, a record that does not parse, a temp file)
    /// is removed once old, a fresh one is kept; a complete pair the ledger
    /// does not know is kept and counted.
    /// Remove the body loop or the orphan loop of `sweep_blocking` and the
    /// matching assertion fails.
    #[tokio::test]
    async fn the_sweep_purges_old_decided_bodies_and_stray_files_whatever_the_grant_does() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        let day = 86_400;
        let w_old = plant(rt, "aaaaaaaa", "w old", now - 40 * day, true);
        decide(
            rt,
            ActKind::DropWithdrawn,
            "aaaaaaaa",
            &w_old.id,
            now - 31 * day,
        );
        let r_old = plant(rt, "aaaaaaaa", "r old", now - 40 * day, true);
        decide(
            rt,
            ActKind::DropRejected,
            "aaaaaaaa",
            &r_old.id,
            now - 31 * day,
        );
        let r_new = plant(rt, "aaaaaaaa", "r new", now - 40 * day, true);
        decide(
            rt,
            ActKind::DropRejected,
            "aaaaaaaa",
            &r_new.id,
            now - 29 * day,
        );
        let pending = plant(rt, "aaaaaaaa", "pending", now - 60 * day, true);
        let promoted = plant(rt, "aaaaaaaa", "promoted", now - 60 * day, true);
        decide(
            rt,
            ActKind::DropPromoted,
            "aaaaaaaa",
            &promoted.id,
            now - 50 * day,
        );
        // a complete pair the ledger knows nothing about: kept, counted
        let silent = plant(rt, "bbbbbbbb", "silent", now - day, false);
        for ext in ["json", "md"] {
            age(&rt.drops_dir.join(format!("{}.{ext}", silent.id)), 7_200);
        }
        // a body whose record is gone: fresh is kept, old is removed
        let fresh = plant(rt, "bbbbbbbb", "fresh orphan", now, false);
        std::fs::remove_file(rt.drops_dir.join(format!("{}.json", fresh.id))).unwrap();
        let stale = plant(rt, "bbbbbbbb", "stale orphan", now - day, false);
        std::fs::remove_file(rt.drops_dir.join(format!("{}.json", stale.id))).unwrap();
        age(&body_of(rt, &stale.id), 7_200);
        // a record that does not parse, and its body, once old
        let junk = rt.drops_dir.join("d-00000002.json");
        std::fs::write(&junk, b"{ not a record").unwrap();
        age(&junk, 7_200);
        let old_tmp = rt.drops_dir.join(".d-00000000.json.00000000deadbeef.tmp");
        let new_tmp = rt.drops_dir.join(".d-00000001.json.11111111deadbeef.tmp");
        std::fs::write(&old_tmp, b"x").unwrap();
        std::fs::write(&new_tmp, b"x").unwrap();
        age(&old_tmp, 7_200);

        let swept = sweep_blocking(rt, now).expect("the ledger reads");
        assert_eq!(
            swept,
            Swept {
                bodies: 3,
                orphans: 3,
                unrecorded: 1
            }
        );
        for gone in [&w_old, &r_old, &promoted] {
            assert!(!body_of(rt, &gone.id).exists(), "{}", gone.id);
            assert!(
                rt.drops_dir.join(format!("{}.json", gone.id)).exists(),
                "the record stays"
            );
        }
        for kept in [&r_new, &pending, &fresh, &silent] {
            assert!(body_of(rt, &kept.id).exists(), "{}", kept.id);
        }
        assert!(rt.drops_dir.join(format!("{}.json", silent.id)).exists());
        assert!(!body_of(rt, &stale.id).exists());
        assert!(!rt.drop_index.lock().unwrap().contains(&stale.id));
        assert!(!junk.exists());
        assert!(!old_tmp.exists() && new_tmp.exists());
        assert_eq!(
            sweep_blocking(rt, now),
            Some(Swept {
                unrecorded: 1,
                ..Swept::default()
            }),
            "idempotent"
        );
    }

    /// GAPI2R P3: a promoted drop whose act is in the ledger and whose body is
    /// still on disk (the promote's own delete failed) loses the body at the
    /// sweep, whatever its age; the record stays; a pending drop is untouched.
    /// Remove the `DropState::Promoted => true` arm and the body stays.
    #[tokio::test]
    async fn the_sweep_finishes_a_promote_by_deleting_the_body_it_left() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        let promoted = plant(rt, "aaaaaaaa", "promoted", now, true);
        decide(rt, ActKind::DropPromoted, "aaaaaaaa", &promoted.id, now);
        let pending = plant(rt, "aaaaaaaa", "pending", now, true);
        assert!(body_of(rt, &promoted.id).exists());
        let swept = sweep_blocking(rt, now).expect("the ledger reads");
        assert_eq!(swept.bodies, 1);
        assert!(!body_of(rt, &promoted.id).exists());
        assert!(rt.drops_dir.join(format!("{}.json", promoted.id)).exists());
        assert!(body_of(rt, &pending.id).exists());
    }

    /// D3: an unreadable ledger cannot say what is a stray file, so the sweep
    /// removes nothing.
    #[tokio::test]
    async fn the_sweep_does_nothing_while_the_ledger_cannot_be_read() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        let stale = plant(rt, "bbbbbbbb", "stale", now, false);
        for ext in ["json", "md"] {
            age(&rt.drops_dir.join(format!("{}.{ext}", stale.id)), 7_200);
        }
        rt.store_derived(Derived {
            everything_paused: Some("unreadable".to_string()),
            ..Derived::default()
        });
        assert_eq!(sweep_blocking(rt, now), None);
        assert!(body_of(rt, &stale.id).exists());
    }

    /// D3: the sweep runs at boot, from the store ticker, with no guest call
    /// at all. Remove the call in the ticker loop and the stray files stay.
    #[tokio::test]
    async fn the_store_ticker_runs_the_sweep_at_boot() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        let stale = plant(rt, "bbbbbbbb", "stale", now, false);
        std::fs::remove_file(rt.drops_dir.join(format!("{}.json", stale.id))).unwrap();
        age(&body_of(rt, &stale.id), 7_200);
        let tasks = spawn_tasks(Arc::clone(&h));
        let mut gone = false;
        for _ in 0..80 {
            if !body_of(rt, &stale.id).exists() {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        for t in tasks {
            t.abort();
        }
        assert!(gone, "the boot sweep did not run");
    }

    /// D4: whether an append that reported a failure landed is read from the
    /// refreshed view, never assumed. (The ledger's half-landed seam is
    /// `cfg(test)` in kb-core and is not reachable from this crate, so the
    /// decision function is tested with each view.)
    #[test]
    fn a_failed_append_is_judged_by_the_refreshed_view() {
        let id = "d-00000001";
        let status = |state| DropStatus {
            state,
            decided: None,
            promoted: None,
            rejected_via_api: false,
        };
        let mut holds = Derived::default();
        holds
            .drops
            .insert(id.to_string(), status(DropState::Pending));
        let empty = Derived::default();
        let unreadable = Derived {
            everything_paused: Some("x".to_string()),
            ..Derived::default()
        };
        assert_eq!(submit_landed(&holds, id), Landed::Yes);
        assert_eq!(submit_landed(&empty, id), Landed::No);
        assert_eq!(submit_landed(&unreadable, id), Landed::Unknown);
        let mut withdrawn = Derived::default();
        withdrawn
            .drops
            .insert(id.to_string(), status(DropState::Withdrawn));
        assert_eq!(withdraw_landed(&withdrawn, id), Landed::Yes);
        assert_eq!(withdraw_landed(&holds, id), Landed::No);
        assert_eq!(withdraw_landed(&unreadable, id), Landed::Unknown);
    }

    /// D8: the retry on a moved head. A row lands between the view and the
    /// append: the call looks again and files, and the first attempt's files
    /// are taken back (two files, one act). Return `unavailable` at the retry
    /// and this is not `New`; drop the discard and four files remain.
    #[tokio::test]
    async fn a_moved_head_is_retried_once_and_the_first_attempts_files_are_taken_back() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (_, rec) = grant_token(rt, true);
        let sub =
            drops::validate_submission(Some("T"), None, None, b"# T\n", &rt.drop_caps).unwrap();
        let now = chrono::Utc::now().timestamp();
        let mut move_head = |attempt: usize, _: &str| {
            if attempt == 0 {
                store_act(rt, ActKind::StoreOk);
            }
        };
        let filed = file_drop_with(&h, rt, &sub, &rec, "n", now, &mut move_head);
        assert!(matches!(filed, Filed::New { .. }));
        assert_eq!(drop_file_names(rt).len(), 2, "{:?}", drop_file_names(rt));
        assert_eq!(kinds(rt, ActKind::DropSubmitted), 1);
        assert_eq!(rt.drop_index.lock().unwrap().len(), 1);
    }

    /// D8: a submit that loses all its tries but the last is filed, with one
    /// act and one pair of files. Put the bound back to two and it is
    /// `Unavailable`.
    #[tokio::test]
    async fn a_submit_that_loses_four_races_in_a_row_is_still_filed() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (_, rec) = grant_token(rt, true);
        let sub =
            drops::validate_submission(Some("T"), None, None, b"# T\n", &rt.drop_caps).unwrap();
        let now = chrono::Utc::now().timestamp();
        let mut move_head = |attempt: usize, _: &str| {
            if attempt < ACT_TRIES - 1 {
                store_act(rt, ActKind::StoreOk);
            }
        };
        let filed = file_drop_with(&h, rt, &sub, &rec, "n", now, &mut move_head);
        assert!(matches!(filed, Filed::New { .. }));
        assert_eq!(kinds(rt, ActKind::StoreOk), ACT_TRIES - 1);
        assert_eq!(kinds(rt, ActKind::DropSubmitted), 1);
        assert_eq!(drop_file_names(rt).len(), 2, "{:?}", drop_file_names(rt));
    }

    /// The daemon's own acts wait for a drop call that is under way, so a burst
    /// of them (one per new key at boot) cannot move the ledger's head between
    /// a submit's decision and its append. Take the lock out of `announce` and
    /// the act is there while the lock is held.
    #[tokio::test]
    async fn the_daemons_own_acts_wait_for_the_drop_call_under_way() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let held = rt.drops_lock.lock().await;
        let st = Arc::clone(&h);
        let writer = tokio::spawn(async move {
            let n = NewAct::new(1, ActKind::StoreOk, "daemon", Via::Daemon);
            announce(&st, n).await
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(kinds(rt, ActKind::StoreOk), 0, "written under a drop call");
        drop(held);
        writer.await.unwrap().unwrap();
        assert_eq!(kinds(rt, ActKind::StoreOk), 1);
    }

    /// D8: a head that moves on every attempt gives up as `unavailable` and
    /// leaves nothing behind.
    #[tokio::test]
    async fn a_head_that_keeps_moving_gives_up_unavailable_and_leaves_no_file() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (_, rec) = grant_token(rt, true);
        let sub =
            drops::validate_submission(Some("T"), None, None, b"# T\n", &rt.drop_caps).unwrap();
        let now = chrono::Utc::now().timestamp();
        let mut move_head = |_: usize, _: &str| store_act(rt, ActKind::StoreOk);
        let filed = file_drop_with(&h, rt, &sub, &rec, "n", now, &mut move_head);
        assert!(matches!(filed, Filed::Unavailable));
        assert!(drop_file_names(rt).is_empty(), "{:?}", drop_file_names(rt));
        assert_eq!(kinds(rt, ActKind::DropSubmitted), 0);
        assert!(rt.drop_index.lock().unwrap().is_empty());
    }

    /// D8: "the last 24 hours" of the daily cap. With a cap of one a drop filed
    /// 23 hours ago uses the day; one filed 25 hours ago does not. Replace the
    /// window test by `true` and the second grant is refused.
    #[tokio::test]
    async fn a_drop_filed_25_hours_ago_does_not_count_against_the_daily_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "drops_per_day = 1\n");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        let hour = 3_600;
        plant(rt, "aaaaaaaa", "recent", now - 23 * hour, true);
        plant(rt, "bbbbbbbb", "old", now - 25 * hour, true);
        let (_, base) = grant_token(rt, true);
        let as_grant = |id: &str| TokenRecord {
            id: id.to_string(),
            ..base.clone()
        };
        let sub =
            drops::validate_submission(Some("T"), None, None, b"# T\n", &rt.drop_caps).unwrap();
        assert!(matches!(
            file_drop(&h, rt, &sub, &as_grant("aaaaaaaa"), "n", now),
            Filed::Quota
        ));
        assert!(matches!(
            file_drop(&h, rt, &sub, &as_grant("bbbbbbbb"), "n", now),
            Filed::New { .. }
        ));
        assert_eq!(drop_usage(rt, "aaaaaaaa", now), Ok((1, 1)));
    }

    /// D6: with another grant's meta file made unreadable, this grant's submit,
    /// list and identity still work (they read the index and their own metas,
    /// never every grant's). List the directory again in `file_drop` and the
    /// submit is `unavailable`.
    #[tokio::test]
    async fn another_grants_unreadable_record_does_not_break_this_grants_drop_calls() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (ta, _) = grant_token(rt, true);
        let (tb, _) = grant_token(rt, true);
        let (status, v) = answer(serve(&h, full_submit(&ta, "", "# A\n\nfirst\n")).await).await;
        assert_eq!(status, 201, "{v}");
        let theirs = rt
            .drops_dir
            .join(format!("{}.json", v["id"].as_str().unwrap()));
        std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&theirs).is_ok() {
            std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o600)).unwrap();
            return; // can read through the permission: the premise is impossible
        }
        let (status, v) = answer(serve(&h, full_submit(&tb, "", "# B\n\nsecond\n")).await).await;
        assert_eq!(status, 201, "{v}");
        let (status, v) = answer(serve(&h, get_req(&tb, "/g/v1/drops")).await).await;
        assert_eq!(status, 200, "{v}");
        assert_eq!(v["drops"].as_array().unwrap().len(), 1, "{v}");
        let (status, v) = answer(serve(&h, get_req(&tb, "/g/v1/")).await).await;
        assert_eq!(status, 200, "{v}");
        std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    /// D5: a drop store that cannot be read does not take a read call down:
    /// identity answers 200 (the drop budgets say nothing is left). Read the
    /// directory on the identity path again and it is a 503.
    #[tokio::test]
    async fn identity_answers_when_the_drop_store_cannot_be_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, _) = grant_token(rt, true);
        std::fs::set_permissions(&rt.drops_dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&rt.drops_dir).is_ok() {
            std::fs::set_permissions(&rt.drops_dir, std::fs::Permissions::from_mode(0o700))
                .unwrap();
            return; // can read through the permission: the premise is impossible
        }
        let (status, v) = answer(serve(&h, get_req(&token, "/g/v1/")).await).await;
        std::fs::set_permissions(&rt.drops_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(status, 200, "{v}");
        assert_eq!(v["caps"]["drop"], true);
    }

    // ----- GHOST2R2: the second review round -----

    /// A token naming `kbs`, with the drop right, written to the store.
    fn token_for(rt: &GuestRuntime, kbs: &[&str]) -> (String, TokenRecord) {
        let now = chrono::Utc::now().timestamp();
        let (token, rec) = reader_tokens::issue(
            &reader_tokens::GUEST,
            "t",
            kbs.iter().map(|k| k.to_string()).collect(),
            now - 10,
            now + 10_000,
            true,
        )
        .unwrap();
        reader_tokens::write_record(rt.store.dir(), &rec).unwrap();
        (token, rec)
    }

    /// E1 (the rule itself is in kb-core): a submit whose link is relative to
    /// the page in disguise is refused over the wire.
    #[tokio::test]
    async fn a_same_scheme_relative_link_is_refused_at_the_submit() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, _) = grant_token(rt, true);
        let (status, v) = answer(
            serve(
                &h,
                full_submit(&token, "", "# T\n\n[x](https:/api/reindex)\n"),
            )
            .await,
        )
        .await;
        assert_eq!(
            (status, v["code"].as_str()),
            (422, Some("drop-html")),
            "{v}"
        );
        assert!(drop_file_names(rt).is_empty());
    }

    /// E2: a call QUEUED behind the grant's lock runs with the record as it is
    /// after the wait, not the one it was admitted with. The operator removes
    /// the drop right and the corpus while a drop list and a corpus list wait.
    /// Delete `let rec = &fresh;` in `handle` and the list answers 200 and the
    /// corpus list is served from `beta`.
    #[tokio::test]
    async fn queued_calls_run_with_the_record_as_it_is_after_the_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, rec) = token_for(rt, &["beta"]);
        let lock = rt.grant_lock(&rec.id);
        let held = lock.lock().await;
        let spawn_get = |path: &'static str| {
            tokio::spawn({
                let h = Arc::clone(&h);
                let req = get_req(&token, path);
                async move { serve(&h, req).await }
            })
        };
        let drops_call = spawn_get("/g/v1/drops");
        tokio::time::sleep(Duration::from_millis(100)).await;
        let docs_call = spawn_get("/g/v1/docs?kb=beta");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut rewritten = rec.clone();
        rewritten.drop = false;
        rewritten.kbs = vec!["nowhere".to_string()];
        reader_tokens::write_record(rt.store.dir(), &rewritten).unwrap();
        tokio::time::sleep(reader_tokens::RECHECK + Duration::from_secs(1)).await;
        drop(held);
        let (status, v) = answer(drops_call.await.unwrap()).await;
        assert_eq!(
            (status, v["code"].as_str()),
            (403, Some("drop-disabled")),
            "{v}"
        );
        let (_, v) = answer(docs_call.await.unwrap()).await;
        assert_eq!(v["code"].as_str(), Some("not-in-grant"), "{v}");
        let rows = access_log(rt);
        assert_eq!(rows.len(), 2, "{rows:?}");
        let list = rows.iter().find(|r| matches!(r.verb, Verb::List)).unwrap();
        assert!(
            list.kb.is_none() && list.doc.is_none(),
            "the row names no corpus or document of the removed grant: {list:?}"
        );
        let drops_row = rows.iter().find(|r| matches!(r.verb, Verb::Drops)).unwrap();
        assert_eq!(drops_row.code.as_deref(), Some("drop-disabled"));
    }

    /// E3: an index entry lost (a call admitted by a replaced runtime filed its
    /// drop into the old runtime's index) is back after ONE ticker pass and the
    /// owner's list shows the drop. Remove the heal call in `store_tick` and
    /// the list stays empty.
    #[tokio::test]
    async fn the_ticker_puts_back_a_drop_the_index_lost() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, rec) = grant_token(rt, true);
        let now = chrono::Utc::now().timestamp();
        let meta = plant(rt, &rec.id, "Lost entry", now - 10, true);
        rt.drop_index.lock().unwrap().remove(&meta.id);
        let (status, v) = answer(serve(&h, get_req(&token, "/g/v1/drops")).await).await;
        assert_eq!(status, 200);
        assert!(v["drops"].as_array().unwrap().is_empty(), "{v}");
        store_tick(&h).await;
        assert!(rt.drop_index.lock().unwrap().contains(&meta.id));
        let (_, v) = answer(serve(&h, get_req(&token, "/g/v1/drops")).await).await;
        assert_eq!(v["drops"].as_array().unwrap().len(), 1, "{v}");
        let (status, v) = answer(
            serve(
                &h,
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/g/v1/drops/{}", meta.id))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await,
        )
        .await;
        assert_eq!(status, 200, "the healed drop can be withdrawn: {v}");
    }

    /// E3: a record that could not be read is skipped, and indexed once it
    /// reads again (here: a directory stands where the record is, then the
    /// record comes back). Remove the retry (index only at boot) and the second
    /// pass adds nothing.
    #[tokio::test]
    async fn a_record_that_was_unreadable_is_indexed_once_it_reads_again() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        let meta = plant(rt, "aaaaaaaa", "Heals", now - 10, true);
        rt.drop_index.lock().unwrap().remove(&meta.id);
        let json = rt.drops_dir.join(format!("{}.json", meta.id));
        let aside = rt.drops_dir.join(format!("{}.json.aside", meta.id));
        std::fs::rename(&json, &aside).unwrap();
        std::fs::create_dir(&json).unwrap();
        assert_eq!(heal_blocking(rt), 0);
        assert!(!rt.drop_index.lock().unwrap().contains(&meta.id));
        std::fs::remove_dir(&json).unwrap();
        std::fs::rename(&aside, &json).unwrap();
        assert_eq!(heal_blocking(rt), 1);
        assert!(rt.drop_index.lock().unwrap().contains(&meta.id));
        assert_eq!(heal_blocking(rt), 0, "nothing left to heal");
    }

    /// E3: a submit that finishes after the daemon's shutdown / restart signal
    /// fired files nothing and answers `unavailable`, with its row. Remove the
    /// check after the body and the drop is filed (201).
    #[tokio::test]
    async fn a_submit_that_finishes_after_the_shutdown_signal_files_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, _) = grant_token(rt, true);
        let md = b"# Late\n\nbody\n";
        let (tx, body) = chan_body();
        tx.send(Ok(Bytes::from_static(&md[..4]))).unwrap();
        let call = tokio::spawn({
            let h = Arc::clone(&h);
            let req = submit_req(&token, "", md.len(), body);
            async move { serve(&h, req).await }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        h.shutdown.send_replace(true);
        tx.send(Ok(Bytes::from_static(&md[4..]))).unwrap();
        drop(tx);
        let (status, v) = answer(call.await.unwrap()).await;
        assert_eq!(
            (status, v["code"].as_str()),
            (503, Some("unavailable")),
            "{v}"
        );
        assert!(drop_file_names(rt).is_empty());
        assert_eq!(kinds(rt, ActKind::DropSubmitted), 0);
        let rows = access_log(rt);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(matches!(rows[0].verb, Verb::Drop) && rows[0].status == 503);
    }

    /// E3: a drop call queued behind the grant's lock when the signal fires does
    /// not act after the lock. Remove the check after the lock and the list is
    /// served (200).
    #[tokio::test]
    async fn a_drop_call_queued_when_the_shutdown_signal_fires_does_not_act() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, rec) = grant_token(rt, true);
        let lock = rt.grant_lock(&rec.id);
        let held = lock.lock().await;
        let call = tokio::spawn({
            let h = Arc::clone(&h);
            let req = get_req(&token, "/g/v1/drops");
            async move { serve(&h, req).await }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        h.shutdown.send_replace(true);
        drop(held);
        let (status, v) = answer(call.await.unwrap()).await;
        assert_eq!(
            (status, v["code"].as_str()),
            (503, Some("unavailable")),
            "{v}"
        );
        assert_eq!(access_log(rt).len(), 1);
    }

    /// E4: the ledger comes back EMPTY (readable, shorter) with three complete
    /// old drops on disk: the sweep deletes none of them and says so; an old
    /// temp file and an old body with no record beside them are removed. Bring
    /// back the old rule (an unknown complete pair is removed after an hour) and
    /// the six files go.
    #[tokio::test]
    async fn the_sweep_never_deletes_a_complete_drop_because_the_ledger_is_silent() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        let pairs: Vec<DropMeta> = (0..3)
            .map(|i| plant(rt, "aaaaaaaa", &format!("old {i}"), now - 2 * 86_400, false))
            .collect();
        for m in &pairs {
            for ext in ["json", "md"] {
                age(&rt.drops_dir.join(format!("{}.{ext}", m.id)), 7_200);
            }
        }
        let old_tmp = rt.drops_dir.join(".d-00000000.json.00000000deadbeef.tmp");
        std::fs::write(&old_tmp, b"x").unwrap();
        age(&old_tmp, 7_200);
        let lone = rt.drops_dir.join("d-0000000a.md");
        std::fs::write(&lone, b"# body with no record\n").unwrap();
        age(&lone, 7_200);
        assert!(rt.derived().drops.is_empty() && rt.derived().everything_paused.is_none());
        let swept = sweep_blocking(rt, now).expect("the ledger reads");
        assert_eq!(
            swept,
            Swept {
                bodies: 0,
                orphans: 2,
                unrecorded: 3
            }
        );
        for m in &pairs {
            assert!(rt.drops_dir.join(format!("{}.json", m.id)).exists());
            assert!(body_of(rt, &m.id).exists());
            assert!(rt.drop_index.lock().unwrap().contains(&m.id));
        }
        assert!(!old_tmp.exists() && !lone.exists());
    }

    /// E5: a body shorter than its declared length (a connection that closed
    /// early, delivered as a clean end of stream) is a broken body, never a
    /// drop. Remove the length check after the read and it is filed (201).
    #[tokio::test]
    async fn a_body_shorter_than_its_declared_length_is_a_broken_body() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, _) = grant_token(rt, true);
        let md = "# Cut short\n\nthe rest never came\n";
        let (status, v) =
            answer(serve(&h, submit_req(&token, "", 100, Body::from(md.to_string()))).await).await;
        assert_eq!(
            (status, v["code"].as_str()),
            (400, Some("bad-request")),
            "{v}"
        );
        assert!(drop_file_names(rt).is_empty());
        assert_eq!(kinds(rt, ActKind::DropSubmitted), 0);
        let rows = access_log(rt);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(matches!(rows[0].verb, Verb::Drop) && rows[0].status == 400);
    }

    /// E6: a key revoked while its call queued gets the ONE 401 and no row
    /// when the lock wait times out, not a 503 with a row. Remove the liveness
    /// check in the timeout arm and the answer is 503.
    #[tokio::test]
    async fn a_key_revoked_while_its_call_queues_gets_the_one_401_at_the_lock_timeout() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (token, rec) = grant_token(rt, true);
        // longer than the token store's re-check, so the timeout sees the revocation
        rt.grant_lock_wait_ms.store(
            (reader_tokens::RECHECK + Duration::from_secs(1)).as_millis() as u64,
            Ordering::Relaxed,
        );
        let lock = rt.grant_lock(&rec.id);
        let _held = lock.lock().await;
        let call = tokio::spawn({
            let h = Arc::clone(&h);
            let req = get_req(&token, "/g/v1/");
            async move { serve(&h, req).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut dead = rec.clone();
        dead.revoked = true;
        dead.revoked_at = Some(chrono::Utc::now().timestamp());
        reader_tokens::write_record(rt.store.dir(), &dead).unwrap();
        let r = tokio::time::timeout(Duration::from_secs(15), call)
            .await
            .expect("the wait is bounded")
            .unwrap();
        let b = unauthorized();
        assert_eq!(r.status(), b.status());
        assert_eq!(r.headers(), b.headers());
        let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        assert!(bytes.is_empty());
        assert!(access_log(rt).is_empty(), "a revoked call leaves no row");
    }

    /// E7 (D5): with `<state>/guest/drops` a regular FILE the daemon boots, the
    /// store is unavailable, and identity still answers 200 with both drop
    /// budgets saying nothing is left. Answer `unavailable` there instead and
    /// this is a 503. (A file stands in for an unreadable directory: it fails
    /// for a superuser too.)
    #[tokio::test]
    async fn identity_says_nothing_is_left_when_the_drops_path_is_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = kb_core::paths::KbPaths::rooted_at(tmp.path(), "t");
        let dir = paths.guest_drops_dir();
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::fs::write(&dir, b"not a directory").unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        assert!(rt.drops.is_err(), "the premise: the store did not open");
        let (token, _) = grant_token(rt, true);
        let (status, v) = answer(serve(&h, get_req(&token, "/g/v1/")).await).await;
        assert_eq!(status, 200, "{v}");
        assert_eq!(v["caps"]["drop"], true);
        let d = &v["limits"]["drops"];
        assert_eq!(d["pending"]["left"], 0, "{v}");
        assert_eq!(d["per_day"]["left"], 0, "{v}");
        assert!(d["pending"]["cap"].as_u64().unwrap() > 0, "{v}");
    }

    /// E7 (D4): an append that REPORTED a failure after its line reached the
    /// ledger keeps the drop and answers filed. The test writes the drop's act
    /// into `acts.jsonl` itself, makes the file read-only and lets the append
    /// fail. Replace the `Landed::Yes` arm with a discard and the files are gone.
    #[tokio::test]
    async fn an_append_that_failed_but_landed_keeps_the_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let (_, rec) = grant_token(rt, true);
        let sub =
            drops::validate_submission(Some("T"), None, None, b"# T\n", &rt.drop_caps).unwrap();
        let now = chrono::Utc::now().timestamp();
        // The ledger file exists only after a first act.
        store_act(rt, ActKind::StoreOk);
        rt.refresh_derived();
        let path = acts_file(tmp.path());
        let mut premise = true;
        let mut land = |_: usize, id: &str| {
            use std::io::Write as _;
            let mut row = act(rt.derived().head + 1, now, ActKind::DropSubmitted, &rec.id);
            row.by = rec.id.clone();
            row.via = Via::Guest;
            row.drop = Some(id.to_string());
            let mut line = serde_json::to_string(&row).unwrap();
            line.push('\n');
            std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(line.as_bytes())
                .unwrap();
            premise = make_ledger_unappendable(&path);
        };
        let filed = file_drop_with(&h, rt, &sub, &rec, "n", now, &mut land);
        if !premise {
            return; // this process can write through the permission
        }
        assert!(matches!(filed, Filed::New { .. }));
        assert_eq!(drop_file_names(rt).len(), 2, "{:?}", drop_file_names(rt));
        assert_eq!(rt.drop_index.lock().unwrap().len(), 1);
        assert_eq!(kinds(rt, ActKind::DropSubmitted), 1);
    }

    /// E7 (D3): the sweep runs at boot and then once an hour, not on every 5 s
    /// tick; the clock is injected. Make `due` always true and the second tick
    /// removes the orphan.
    #[tokio::test]
    async fn a_second_tick_right_after_a_sweep_does_not_sweep() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        let mut clock = SweepClock::default();
        let t0 = Instant::now();
        assert!(sweep_tick(rt, &mut clock, t0, now).await, "boot sweep");
        let lone = rt.drops_dir.join("d-0000000a.md");
        std::fs::write(&lone, b"# body with no record\n").unwrap();
        age(&lone, 7_200);
        assert!(!sweep_tick(rt, &mut clock, t0 + Duration::from_secs(5), now).await);
        assert!(lone.exists(), "no sweep five seconds after the last");
        assert!(sweep_tick(rt, &mut clock, t0 + SWEEP_EVERY, now).await);
        assert!(!lone.exists(), "the hourly sweep removes it");
    }

    /// E7 (D3): the clock is stamped only when a sweep RAN. With the ledger
    /// unreadable nothing runs and the next tick tries again at once. Stamp
    /// before sweeping and the second call is skipped.
    #[tokio::test]
    async fn a_sweep_that_could_not_run_is_retried_on_the_next_tick() {
        let tmp = tempfile::tempdir().unwrap();
        let h = drop_handles(tmp.path(), "");
        let rt = h.guest.runtime().unwrap();
        let now = chrono::Utc::now().timestamp();
        rt.store_derived(Derived {
            everything_paused: Some("unreadable".to_string()),
            ..Derived::default()
        });
        let mut clock = SweepClock::default();
        let t0 = Instant::now();
        assert!(!sweep_tick(rt, &mut clock, t0, now).await);
        assert!(clock.last.is_none(), "nothing ran, nothing stamped");
        rt.refresh_derived();
        assert!(
            sweep_tick(rt, &mut clock, t0 + Duration::from_secs(5), now).await,
            "the next tick sweeps"
        );
        assert_eq!(clock.last, Some(t0 + Duration::from_secs(5)));
    }
}
