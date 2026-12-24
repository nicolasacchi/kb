//! The operator's view of the guest tier: `/api/guest` (overview),
//! `/api/guest/log`, `POST /api/guest/pause` and `POST /api/guest/resume`
//! (GAPI1), and the operator's decisions on drops (GAPI2): `GET
//! /api/guest/drops`, `GET /api/guest/drops/{id}` and `POST` `reject`,
//! `restore` and `promote` under it. All of them ride the `/api` nest, so
//! `auth_bearer` and `host_guard` apply; none is reachable on the guest or
//! the reader Host (those are diverted or refused before `/api`).
//!
//! * `[guest]` absent or off ([`GuestMount::Off`]): EVERY route answers a
//!   bodiless 404 with no header naming the feature, and creates nothing.
//! * Enabled but refused at boot ([`GuestMount::Unmounted`]): the overview
//!   says so (`state: "unmounted"` plus the problems); the other routes answer
//!   a 409 problem.
//!
//! PAUSE and REJECT NARROW and ride plain `auth_bearer` (plus the Origin rule
//! of [`narrowing_origin`]); RESUME, RESTORE and PROMOTE WIDEN and are behind
//! the guest gate ([`guest_gate`](super::guest_gate::guest_gate)). Never the
//! other way round.
//!
//! GUEST-AUTHORED TEXT. The text a guest chooses that reaches this API is an
//! access row's query `q` and a drop's `title`, `note`, `tags` and body. It is
//! returned only when [`guest_reads_text`] says the request passed the gate's
//! read rule; any other read gets the row without it (an access row keeps
//! `q_len`). The acts ledger carries no guest-authored field (its fields are
//! ids, hashes, sizes, the operator's own words and daemon reasons); `extra`,
//! the bag of fields a newer binary may have written, is withheld because
//! nothing says what it holds. The overview holds no guest-authored text at
//! all (a grant's label is the operator's own word). No guest text is ever in
//! an act, an event, a log line, a problem body or a file name; the ONE place
//! a drop's text becomes corpus text is [`promote`], whose file is
//! [`drops::compose_promoted`]'s output, written by
//! `kb_core::capture::capture`.
//!
//! The acts ledger is appended to ONLY through `GuestRuntime::append_act_if`
//! (or `append_act`) followed by [`on_act`], in one blocking closure: `on_act`
//! rebuilds the budget on a resume, which scans the access log. These routes
//! never take a grant's call lock and never touch the two pre-auth answers of
//! the guest Host. A GET emits nothing; each append emits exactly one
//! `guest.updated` (through `on_act`).
//!
//! THE DROP MUTATIONS (reject, restore, promote) run in a task of their own
//! ([`in_own_task`]) that takes `drops_lock` and keeps it until the blocking
//! work ends: a client that hangs up drops the awaiting handler, never the
//! work, so the lock is never released while a file or the ledger is still
//! being written, and the daemon's retention sweep (which takes the same lock)
//! never interleaves with a promote. Lock order: `drops_lock`, then leaf std
//! mutexes on a blocking thread; never a grant's call lock.

use crate::guest_runtime::{Derived, GuestMount, GuestRuntime, IndexedDrop};
use crate::middleware::Identity;
use crate::routes::boundary::{self, grant};
use crate::routes::guest::{landed_act, on_act, shutting_down, warn_limited};
use crate::routes::guest_gate::{
    guest_gate, guest_passes_mutation, guest_reads_text, narrowing_origin,
};
use crate::routes::reader::kb_name_ok;
use crate::state::KbHandles;
use crate::terminal::gate::{disabled, Problem as GateProblem};
use axum::{
    body::{Body, Bytes},
    extract::{rejection::BytesRejection, Path, RawQuery, State},
    http::{header, HeaderMap, HeaderValue, Response, StatusCode},
    response::IntoResponse,
    Extension, Json,
};
use kb_core::extmap::Pipeline;
use kb_core::guest::access::{AccessRow, Filter, NetSeen, Verb};
use kb_core::guest::acts::{
    Act, ActKind, Conflict, Decided, DropState, DropStatus, NewAct, PauseMark, Via,
};
use kb_core::guest::clean_field;
use kb_core::guest::drops::{self, DropMeta, DropStore};
use kb_core::reader_tokens::{self, TokenRecord};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path as FsPath, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;

const ERR_UNMOUNTED: &str = "urn:kb:errors:guest-unmounted";
const ERR_BAD_REQUEST: &str = "urn:kb:errors:bad-request";
const ERR_UNKNOWN_GRANT: &str = "urn:kb:errors:guest-unknown-grant";
const ERR_UNAVAILABLE: &str = "urn:kb:errors:guest-unavailable";
const ERR_CONFLICT: &str = "urn:kb:errors:guest-conflict";

/// Longest request body (a pause or resume is one grant id and a reason).
const BODY_MAX: usize = 4096;
/// Log page size: default and ceiling.
const LOG_DEFAULT: usize = 50;
const LOG_MAX: usize = 200;
/// Attempts at a compare-and-append before a conflict is reported.
const APPEND_TRIES: usize = 5;

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

fn problem(
    urn: &'static str,
    status: StatusCode,
    title: &'static str,
    detail: impl Into<String>,
) -> Response<Body> {
    GateProblem::response(urn, status, title, detail.into())
}

fn bad_request(detail: impl Into<String>) -> Response<Body> {
    problem(
        ERR_BAD_REQUEST,
        StatusCode::BAD_REQUEST,
        "Bad Request",
        detail,
    )
}

/// 503 carrying the stored reason: it is the daemon's own text.
fn unavailable(why: impl Into<String>) -> Response<Body> {
    problem(
        ERR_UNAVAILABLE,
        StatusCode::SERVICE_UNAVAILABLE,
        "Service Unavailable",
        why,
    )
}

fn unmounted(problems: &[String]) -> Response<Body> {
    problem(
        ERR_UNMOUNTED,
        StatusCode::CONFLICT,
        "Conflict",
        format!(
            "[guest] is enabled but not mounted: {}",
            problems.join("; ")
        ),
    )
}

fn json<T: Serialize>(body: T) -> Response<Body> {
    let mut resp = Json(body).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// The runtime, or the answer a route gives without one.
#[allow(clippy::result_large_err)]
fn runtime(state: &KbHandles) -> Result<&Arc<GuestRuntime>, Response<Body>> {
    match &state.guest {
        GuestMount::Off => Err(disabled()),
        GuestMount::Unmounted { problems } => Err(unmounted(problems)),
        GuestMount::Mounted(rt) => Ok(rt),
    }
}

/// Run one blocking disk read holding the runtime's single operator-read
/// permit. At most one overview / log scan runs at a time; a request that is
/// still waiting for the permit has started nothing, and a request that is
/// dropped mid-scan leaves the permit with the scan (it is released when the
/// closure returns), so an abandoned request cannot be followed by a second
/// scan on top of it. `None`: the permit or the thread could not be had.
async fn exclusive<T: Send + 'static>(
    gate: &Arc<Semaphore>,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let permit = Arc::clone(gate).acquire_owned().await.ok()?;
    tokio::task::spawn_blocking(move || {
        let _held = permit;
        f()
    })
    .await
    .ok()
}

// ---------------------------------------------------------------------------
// GET /api/guest
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct UnmountedView {
    state: &'static str,
    problems: Vec<String>,
}

#[derive(Serialize)]
struct Blocked<'a> {
    kb: &'a str,
    why: &'a str,
}

#[derive(Serialize)]
struct DropsView {
    enabled: bool,
    why_not: Option<String>,
}

#[derive(Serialize)]
struct SessionsOverview {
    /// `[guest] session_roots` is set: a grant with the flag may follow the
    /// sessions in progress under these projects.
    enabled: bool,
    /// The project names (last component of each root), never a path.
    projects: Vec<String>,
}

#[derive(Serialize)]
struct StoreView {
    ok: bool,
    why: Option<&'static str>,
}

#[derive(Serialize)]
struct HeadSeq {
    acts: Option<u64>,
    access: Option<u64>,
}

#[derive(Serialize)]
struct Preauth {
    failures: u64,
    throttled: u64,
    dead_presentations: u64,
    since: i64,
}

#[derive(Serialize)]
struct KbsView {
    granted: Vec<String>,
    effective: Vec<String>,
    blocked: Vec<String>,
}

#[derive(Serialize)]
struct Stats24h {
    calls: u64,
    reads: u64,
    searches: u64,
    lists: u64,
    refusals: u64,
    throttled: u64,
    bytes_out: u64,
    distinct_docs: u64,
}

#[derive(Serialize)]
struct Cap {
    cap: u64,
    used: u64,
}

#[derive(Serialize)]
struct BudgetView {
    bytes: Cap,
    docs: Cap,
}

#[derive(Serialize)]
struct GrantView {
    id: String,
    label: String,
    created: i64,
    expires: i64,
    /// `live`, `expired`, `revoked`, or `not-yet` (created in the future: the
    /// guest surface refuses it like an expired one).
    state: &'static str,
    /// This grant's OWN pause mark.
    paused: Option<PauseMark>,
    /// Paused by any means: its own mark, the global one, or an unreadable
    /// ledger.
    effective_paused: bool,
    drop: bool,
    /// The grant may follow the sessions in progress.
    sessions: bool,
    kbs: KbsView,
    last_call_at: Option<i64>,
    stats24h: Stats24h,
    budget: BudgetView,
    networks: Vec<NetSeen>,
    pending_drops: u64,
}

#[derive(Serialize)]
struct Overview<'a> {
    state: &'static str,
    problems: &'a [String],
    hostname: Option<String>,
    ceiling: Vec<&'a str>,
    blocked: Vec<Blocked<'a>>,
    drops: DropsView,
    sessions: SessionsOverview,
    store: StoreView,
    /// The global pause mark, if any.
    paused_all: Option<PauseMark>,
    /// Why every grant reads as paused although no mark says so: the acts
    /// ledger could not be read.
    ledger_unreadable: Option<String>,
    pending_drops: u64,
    head_seq: HeadSeq,
    log_floor_at: Option<i64>,
    preauth: Preauth,
    edge_warning: bool,
    /// The budget aggregate has been built; until it is, the guest surface
    /// answers `unavailable`.
    budget_built: bool,
    grants: Vec<GrantView>,
}

/// What the blocking part of the overview reads from disk.
struct Disk {
    floor: Option<i64>,
    head_acts: Option<u64>,
    head_access: Option<u64>,
    pending_by_grant: BTreeMap<String, u64>,
}

fn gather(rt: &GuestRuntime, drops: &BTreeMap<String, kb_core::guest::acts::DropStatus>) -> Disk {
    let mut pending_by_grant: BTreeMap<String, u64> = BTreeMap::new();
    if let Ok(store) = &rt.drops {
        if let Ok(metas) = store.list() {
            for m in metas {
                if drops
                    .get(&m.id)
                    .is_some_and(|s| s.state == DropState::Pending)
                {
                    *pending_by_grant.entry(m.grant).or_default() += 1;
                }
            }
        }
    }
    Disk {
        floor: rt
            .access
            .as_ref()
            .ok()
            .and_then(|l| l.floor_at().ok().flatten()),
        head_acts: rt.acts.as_ref().ok().map(|l| l.head_seq()),
        head_access: rt.access.as_ref().ok().map(|l| l.head_seq()),
        pending_by_grant,
    }
}

fn grant_state(rec: &TokenRecord, now: i64) -> &'static str {
    if rec.revoked {
        "revoked"
    } else if !rec.is_live(now) {
        "expired"
    } else if !rec.is_live_in(&reader_tokens::GUEST, now) {
        "not-yet"
    } else {
        "live"
    }
}

/// `GET /api/guest`: the board's one read. Plain `auth_bearer`.
pub async fn overview(State(state): State<Arc<KbHandles>>) -> Response<Body> {
    let rt = match &state.guest {
        GuestMount::Off => return disabled(),
        GuestMount::Unmounted { problems } => {
            return json(UnmountedView {
                state: "unmounted",
                problems: problems.clone(),
            })
        }
        GuestMount::Mounted(rt) => Arc::clone(rt),
    };
    let now = chrono::Utc::now().timestamp();
    let records = boundary::snapshot(&rt.store).await;
    let derived = rt.derived();
    let disk = {
        let rt = Arc::clone(&rt);
        let drops = derived.drops.clone();
        let gate = Arc::clone(&rt.operator_reads);
        match exclusive(&gate, move || gather(&rt, &drops)).await {
            Some(d) => d,
            None => return unavailable("the overview could not read the guest state"),
        }
    };
    // The Host a MOUNTED surface answers on is the configured one, normalised
    // the way the mount normalised it (a name that does not normalise leaves
    // the surface unmounted, so this is `Some` here). The stored label inside
    // `OriginConfig` is read only by `boundary_of`.
    let hostname =
        crate::middleware::normalize_host_label(&state.config.read().await.guest.hostname);
    let caps = (rt.cfg.bytes_per_day, u64::from(rt.cfg.docs_per_day));
    let throttled = rt
        .grant_throttled
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut grants = Vec::new();
    if let Some(recs) = &records {
        let mut sorted: Vec<&TokenRecord> = recs.iter().collect();
        sorted.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
        for rec in sorted {
            let stats = rt
                .aggregates
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .stats(&rec.id, now);
            let used = rt
                .budget
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .stats(&rec.id, now);
            let effective: Vec<String> = grant(&rec.kbs, &rt.allowed, &state)
                .into_iter()
                .map(|g| g.name)
                .collect();
            let blocked: Vec<String> = rec
                .kbs
                .iter()
                .filter(|k| !effective.contains(k))
                .cloned()
                .collect();
            grants.push(GrantView {
                id: rec.id.clone(),
                label: rec.label.clone(),
                created: rec.created,
                expires: rec.expires,
                state: grant_state(rec, now),
                paused: derived.pause.grants.get(&rec.id).cloned(),
                effective_paused: derived.is_paused(&rec.id),
                drop: rec.drop,
                sessions: rec.sessions,
                kbs: KbsView {
                    granted: rec.kbs.clone(),
                    effective,
                    blocked,
                },
                // The aggregate reaches back 24 h from the last start; the
                // persisted last-use map reaches back past it. The later of
                // the two is the truth.
                last_call_at: stats.last_call_at.max(rt.last_used_at(&rec.id)),
                stats24h: Stats24h {
                    calls: stats.calls,
                    reads: stats.reads,
                    searches: stats.searches,
                    lists: stats.lists,
                    refusals: stats.refusals,
                    throttled: throttled.get(&rec.id).copied().unwrap_or(0),
                    bytes_out: stats.bytes_out,
                    distinct_docs: stats.distinct_docs,
                },
                budget: BudgetView {
                    bytes: Cap {
                        cap: caps.0,
                        used: used.bytes_out,
                    },
                    docs: Cap {
                        cap: caps.1,
                        used: used.distinct_docs,
                    },
                },
                networks: stats.networks,
                pending_drops: disk.pending_by_grant.get(&rec.id).copied().unwrap_or(0),
            });
        }
    }
    // Whether THIS request's snapshot was readable: the same answer that lists
    // the grants. (The ticker's `store_denied` flag lags by up to 5 s and is
    // the acts log's business.)
    let store_ok = records.is_some();
    let drops_on = rt.cfg.drops && rt.drops.is_ok();
    let why_not = if !rt.cfg.drops {
        Some("[guest] drops is off".to_string())
    } else {
        rt.drops.as_ref().err().map(|e| format!("drop store: {e}"))
    };
    let pending = derived
        .drops
        .values()
        .filter(|s| s.state == DropState::Pending)
        .count() as u64;
    let ceiling: Vec<&str> = rt.allowed.iter().map(String::as_str).collect();
    let blocked: Vec<Blocked<'_>> = rt
        .blocked
        .iter()
        .map(|(kb, why)| Blocked { kb, why })
        .collect();
    use std::sync::atomic::Ordering::Relaxed;
    json(Overview {
        state: "mounted",
        problems: &rt.problems,
        hostname,
        ceiling,
        blocked,
        drops: DropsView {
            enabled: drops_on,
            why_not: if drops_on { None } else { why_not },
        },
        sessions: SessionsOverview {
            enabled: !rt.cfg.session_roots_clean().is_empty(),
            projects: rt.cfg.session_projects(),
        },
        store: StoreView {
            ok: store_ok,
            why: if store_ok {
                None
            } else {
                Some("the guest token store is unreadable: every token is refused")
            },
        },
        paused_all: derived.pause.all.clone(),
        ledger_unreadable: derived.everything_paused.clone(),
        pending_drops: pending,
        head_seq: HeadSeq {
            acts: disk.head_acts,
            access: disk.head_access,
        },
        log_floor_at: disk.floor,
        preauth: Preauth {
            failures: rt.failures.load(Relaxed),
            throttled: rt.throttled.load(Relaxed),
            dead_presentations: rt.dead_presentations.load(Relaxed),
            since: rt.since,
        },
        edge_warning: rt.edge_warning.load(Relaxed),
        budget_built: rt.budget_built.load(Relaxed),
        grants,
    })
}

// ---------------------------------------------------------------------------
// GET /api/guest/log
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogKind {
    Access,
    Acts,
}

struct LogQuery {
    kind: LogKind,
    grant: Option<String>,
    verb: Option<String>,
    kb: Option<String>,
    doc: Option<String>,
    status: Option<u16>,
    cursor: Option<u64>,
    limit: usize,
}

/// A grant reference as the ledger writes it: `*` is not a log filter, so
/// exactly eight lowercase hex characters.
fn grant_id_ok(g: &str) -> bool {
    g.len() == 8
        && g.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A plain document or drop id: short, no separators.
fn plain_id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn parse_log_query(raw: Option<&str>) -> Result<LogQuery, String> {
    let mut q = LogQuery {
        kind: LogKind::Access,
        grant: None,
        verb: None,
        kb: None,
        doc: None,
        status: None,
        cursor: None,
        limit: LOG_DEFAULT,
    };
    let mut seen: Vec<String> = Vec::new();
    for (k, v) in form_urlencoded::parse(raw.unwrap_or("").as_bytes()) {
        let k = k.into_owned();
        let v = v.into_owned();
        if seen.contains(&k) {
            return Err(format!("`{k}` is given twice"));
        }
        seen.push(k.clone());
        match k.as_str() {
            "kind" => {
                q.kind = match v.as_str() {
                    "access" => LogKind::Access,
                    "acts" => LogKind::Acts,
                    _ => return Err("`kind` is `access` or `acts`".to_string()),
                }
            }
            "grant" => {
                if !grant_id_ok(&v) {
                    return Err("`grant` is an 8-hex grant id".to_string());
                }
                q.grant = Some(v);
            }
            "verb" => {
                if v.is_empty()
                    || v.len() > 32
                    || !v.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                {
                    return Err("`verb` is a lowercase verb name".to_string());
                }
                q.verb = Some(v);
            }
            "kb" => {
                if !kb_name_ok(&v) {
                    return Err("`kb` is not a kb name".to_string());
                }
                q.kb = Some(v);
            }
            "doc" => {
                if !plain_id_ok(&v) {
                    return Err("`doc` is not a document id".to_string());
                }
                q.doc = Some(v);
            }
            "status" => {
                q.status = match v.as_str() {
                    "2" | "3" | "4" | "5" => v.parse().ok(),
                    _ => return Err("`status` is a class digit: 2, 3, 4 or 5".to_string()),
                }
            }
            "cursor" => {
                q.cursor = Some(
                    v.parse::<u64>()
                        .map_err(|_| "`cursor` is a sequence number".to_string())?,
                )
            }
            "limit" => {
                let n = v
                    .parse::<usize>()
                    .map_err(|_| "`limit` is a number".to_string())?;
                if n == 0 || n > LOG_MAX {
                    return Err(format!("`limit` is 1 to {LOG_MAX}"));
                }
                q.limit = n;
            }
            other => return Err(format!("unknown parameter `{other}`")),
        }
    }
    if q.kind == LogKind::Acts && q.status.is_some() {
        return Err("`status` filters the access log only".to_string());
    }
    Ok(q)
}

/// One access row on the wire. `q` is guest-authored text: present only when
/// the request passed the gate's read rule; `q_len` is there either way.
#[derive(Serialize)]
struct AccessOut {
    seq: u64,
    at: i64,
    grant: String,
    verb: Verb,
    #[serde(skip_serializing_if = "Option::is_none")]
    kb: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    doc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rev: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    offset: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    doc_bytes: Option<u64>,
    bytes_out: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    q: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    q_len: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hits: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hit_ids: Option<Vec<String>>,
    status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    net: String,
}

impl AccessOut {
    fn from_row(r: AccessRow, with_text: bool) -> Self {
        let q_len = r
            .q_len
            .or_else(|| r.q.as_ref().map(|q| q.chars().count() as u64));
        Self {
            seq: r.seq,
            at: r.at,
            grant: r.grant,
            verb: r.verb,
            kb: r.kb,
            doc: r.doc,
            rel: r.rel,
            rev: r.rev,
            offset: r.offset,
            limit: r.limit,
            doc_bytes: r.doc_bytes,
            bytes_out: r.bytes_out,
            q: if with_text { r.q } else { None },
            q_len,
            hits: r.hits,
            hit_ids: r.hit_ids,
            status: r.status,
            code: r.code,
            net: r.net,
        }
    }
}

/// One act on the wire: every field the ledger writes, without `extra`.
#[derive(Serialize)]
struct ActOut {
    seq: u64,
    at: i64,
    kind: ActKind,
    by: String,
    via: Via,
    #[serde(skip_serializing_if = "Option::is_none")]
    grant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drop: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kb: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kbs: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drop_flag: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sessions_flag: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<Vec<String>>,
}

impl From<Act> for ActOut {
    fn from(a: Act) -> Self {
        Self {
            seq: a.seq,
            at: a.at,
            kind: a.kind,
            by: a.by,
            via: a.via,
            grant: a.grant,
            drop: a.drop,
            why: a.why,
            reason: a.reason,
            kb: a.kb,
            rel: a.rel,
            id: a.id,
            sha256: a.sha256,
            bytes: a.bytes,
            label: a.label,
            kbs: a.kbs,
            drop_flag: a.drop_flag,
            sessions_flag: a.sessions_flag,
            expires: a.expires,
            refused: a.refused,
        }
    }
}

#[derive(Serialize)]
struct AccessPage {
    kind: &'static str,
    rows: Vec<AccessOut>,
    next_cursor: Option<u64>,
    head_seq: u64,
    log_floor_at: Option<i64>,
    /// `true` when this answer carries access-row query text.
    text_included: bool,
}

#[derive(Serialize)]
struct ActsPage {
    kind: &'static str,
    rows: Vec<ActOut>,
    next_cursor: Option<u64>,
    head_seq: u64,
}

/// `GET /api/guest/log`. Plain `auth_bearer`; guest-authored text only on a
/// request that passes the gate's read rule.
pub async fn log(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response<Body> {
    let rt = match runtime(&state) {
        Ok(rt) => Arc::clone(rt),
        Err(e) => return e,
    };
    let q = match parse_log_query(raw.as_deref()) {
        Ok(q) => q,
        Err(m) => return bad_request(m),
    };
    match q.kind {
        LogKind::Access => {
            let with_text = guest_reads_text(&state, &headers, &identity).await;
            let verb = match &q.verb {
                None => None,
                Some(v) => {
                    match serde_json::from_value::<Verb>(serde_json::Value::String(v.clone())) {
                        Ok(v) => Some(v),
                        Err(_) => return bad_request("`verb` is not an access verb"),
                    }
                }
            };
            let filter = Filter {
                grant: q.grant,
                verb,
                kb: q.kb,
                doc: q.doc,
                status_class: q.status,
            };
            let (cursor, limit) = (q.cursor, q.limit);
            let gate = Arc::clone(&rt.operator_reads);
            let res = exclusive(&gate, move || {
                let log = rt.access.as_ref().map_err(|e| e.clone())?;
                let page = log
                    .page(cursor, limit, &filter)
                    .map_err(|e| e.to_string())?;
                let floor = log.floor_at().map_err(|e| e.to_string())?;
                Ok::<_, String>((page, floor, log.head_seq()))
            })
            .await;
            match res {
                Some(Ok((page, floor, head))) => json(AccessPage {
                    kind: "access",
                    rows: page
                        .rows
                        .into_iter()
                        .map(|r| AccessOut::from_row(r, with_text))
                        .collect(),
                    next_cursor: page.next_before,
                    head_seq: head,
                    log_floor_at: floor,
                    text_included: with_text,
                }),
                Some(Err(why)) => unavailable(format!("access log: {why}")),
                None => unavailable("the access log could not be read"),
            }
        }
        LogKind::Acts => {
            // For acts `verb` is the act KIND and `doc` the drop id. A word that
            // is not an act kind is a 400, never an empty page.
            let kind = match &q.verb {
                None => None,
                Some(v) => {
                    match serde_json::from_value::<ActKind>(serde_json::Value::String(v.clone())) {
                        Ok(k) if k != ActKind::Unknown => Some(k),
                        _ => return bad_request("`verb` of the acts log is an act kind"),
                    }
                }
            };
            let gate = Arc::clone(&rt.operator_reads);
            let res = exclusive(&gate, move || {
                let ledger = rt.acts.as_ref().map_err(|e| e.clone())?;
                ledger.read_snapshot().map_err(|e| e.to_string())
            })
            .await;
            let (all, head) = match res {
                Some(Ok(v)) => v,
                Some(Err(why)) => return unavailable(format!("acts ledger: {why}")),
                None => return unavailable("the acts ledger could not be read"),
            };
            let mut rows: Vec<ActOut> = Vec::new();
            let mut more = false;
            for a in all.into_iter().rev() {
                if q.cursor.is_some_and(|c| a.seq >= c) {
                    continue;
                }
                if q.grant
                    .as_ref()
                    .is_some_and(|g| a.grant.as_ref() != Some(g))
                    || q.kb.as_ref().is_some_and(|k| a.kb.as_ref() != Some(k))
                    || q.doc.as_ref().is_some_and(|d| a.drop.as_ref() != Some(d))
                    || kind.is_some_and(|k| a.kind != k)
                {
                    continue;
                }
                if rows.len() == q.limit {
                    more = true;
                    break;
                }
                rows.push(a.into());
            }
            let next_cursor = if more {
                rows.last().map(|r| r.seq)
            } else {
                None
            };
            json(ActsPage {
                kind: "acts",
                rows,
                next_cursor,
                head_seq: head,
            })
        }
    }
}

// ---------------------------------------------------------------------------
// POST /api/guest/pause and /resume
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct SwitchReq {
    /// An 8-hex grant id; `null`, absent or `*` is every grant.
    #[serde(default)]
    grant: Option<String>,
    /// One line, kept on the act.
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Serialize)]
struct SwitchOut {
    /// `false`: the grant was already in the requested state and nothing was
    /// written.
    changed: bool,
    grant: String,
    seq: Option<u64>,
}

enum Applied {
    Changed(Box<Act>),
    NoOp,
    Unavailable(String),
    Conflict,
}

/// Is `grant` (`*` = everything) carrying a pause mark in this view?
fn marked_paused(d: &crate::guest_runtime::Derived, grant: &str) -> bool {
    if grant == "*" {
        d.pause.all.is_some()
    } else {
        d.pause.grants.contains_key(grant)
    }
}

/// The newest row of the ledger, when it is the act this call tried to write.
fn newest_if_ours(rows: &[Act], kind: ActKind, grant: &str) -> Option<Act> {
    rows.last()
        .filter(|a| a.kind == kind && a.grant.as_deref() == Some(grant))
        .cloned()
}

/// The append reported a failure. The ledger's own doc says the act must be
/// assumed to have happened or not: re-read. When the wanted state IS in
/// effect and the newest row is ours, it landed (the write was durable in the
/// file, the fsync was not confirmed): announce it and answer as changed.
/// Otherwise nothing happened, and the answer is the failure. BLOCKING.
fn settle_failed(
    state: &KbHandles,
    rt: &GuestRuntime,
    kind: ActKind,
    grant: &str,
    why: String,
) -> Applied {
    // `append_act` / `append_act_if` refreshed the cache whether or not the
    // append landed.
    let d = rt.derived();
    if d.everything_paused.is_none() && marked_paused(&d, grant) == (kind == ActKind::Paused) {
        let rows = rt
            .acts
            .as_ref()
            .ok()
            .and_then(|l| l.read_snapshot().ok())
            .map(|(rows, _)| rows)
            .unwrap_or_default();
        if let Some(act) = newest_if_ours(&rows, kind, grant) {
            on_act(state, &act);
            return Applied::Changed(Box::new(act));
        }
    }
    Applied::Unavailable(why)
}

/// What a switch writes besides its kind and grant.
struct Note {
    /// The machine reason: `manual` on a pause, nothing on a resume. Never a
    /// word the caller chose (the board shows it as the daemon's own code).
    why: Option<String>,
    /// The caller's own one line, capped by the ledger at 200.
    reason: Option<String>,
}

/// Decide on ONE `rt.derived()` view and compare-and-append on its head, so
/// two concurrent pauses write one act. The append, `on_act` (which rebuilds
/// the budget on a resume: it scans the access log) and the event are all in
/// the caller's single blocking closure. A PAUSE that keeps losing the race
/// (a burst of acts) appends unconditionally after the bounded tries: a
/// duplicate pause is harmless in the fold, and a refused pause is not. A
/// resume keeps the bound and answers 409. BLOCKING.
fn apply(
    state: &KbHandles,
    rt: &GuestRuntime,
    kind: ActKind,
    grant: &str,
    by: &str,
    via: Via,
    note: Note,
) -> Applied {
    let want_paused = kind == ActKind::Paused;
    let new_act = || {
        let mut n = NewAct::new(chrono::Utc::now().timestamp(), kind, by, via);
        n.grant = Some(grant.to_string());
        n.why = note.why.clone();
        n.reason = note.reason.clone();
        n
    };
    for _ in 0..APPEND_TRIES {
        if let Err(e) = &rt.acts {
            return Applied::Unavailable(e.clone());
        }
        let d = rt.derived();
        if let Some(reason) = d.everything_paused {
            return Applied::Unavailable(reason);
        }
        if marked_paused(&d, grant) == want_paused {
            return Applied::NoOp;
        }
        match rt.append_act_if(d.head, new_act()) {
            Ok(act) => {
                on_act(state, &act);
                return Applied::Changed(Box::new(act));
            }
            Err(Conflict::HeadMoved { .. }) => rt.refresh_derived(),
            Err(Conflict::Failed(e)) => {
                return settle_failed(state, rt, kind, grant, e.to_string())
            }
        }
    }
    if want_paused {
        return match rt.append_act(new_act()) {
            Ok(act) => {
                on_act(state, &act);
                Applied::Changed(Box::new(act))
            }
            Err(e) => settle_failed(state, rt, kind, grant, e),
        };
    }
    Applied::Conflict
}

/// Parse the body (after every gate: an extractor would answer before it).
#[allow(clippy::result_large_err)]
fn parse_switch(body: &Bytes) -> Result<(String, Option<String>), Response<Body>> {
    if body.len() > BODY_MAX {
        return Err(bad_request("request body over 4 KiB"));
    }
    let req: SwitchReq = if body.iter().all(u8::is_ascii_whitespace) {
        SwitchReq::default()
    } else {
        serde_json::from_slice(body).map_err(|_| {
            bad_request("body must be {\"grant\": \"<8 hex>\"|null, \"reason\": string}")
        })?
    };
    let grant = match req.grant.as_deref() {
        None | Some("*") => "*".to_string(),
        Some(g) if grant_id_ok(g) => g.to_string(),
        Some(_) => return Err(bad_request("`grant` is an 8-hex grant id or null")),
    };
    let reason = req
        .reason
        .map(|r| clean_field(&r, 200))
        .filter(|r| !r.is_empty());
    Ok((grant, reason))
}

async fn switch(
    state: Arc<KbHandles>,
    identity: Identity,
    rt: Arc<GuestRuntime>,
    kind: ActKind,
    via: Via,
    body: Result<Bytes, BytesRejection>,
) -> Response<Body> {
    let Ok(body) = body else {
        return bad_request("the request body could not be read (over the size limit?)");
    };
    let (grant, reason) = match parse_switch(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if grant != "*" {
        // Known = any record in the store, dead ones included. An unreadable
        // store cannot say which ids exist: a specific id is refused either
        // way (a pause of an id nobody holds would be a mark no resume can
        // lift, and a future grant with that id would be born paused). Only
        // "everything" needs no store.
        match boundary::snapshot(&rt.store).await {
            Some(recs) if !recs.iter().any(|r| r.id == grant) => {
                return problem(
                    ERR_UNKNOWN_GRANT,
                    StatusCode::NOT_FOUND,
                    "Not Found",
                    "no guest grant has that id",
                )
            }
            None => return unavailable("the guest token store is unreadable"),
            _ => {}
        }
    }
    let note = Note {
        why: (kind == ActKind::Paused).then(|| "manual".to_string()),
        reason,
    };
    let by = identity.user.clone();
    let g = grant.clone();
    let res =
        tokio::task::spawn_blocking(move || apply(&state, &rt, kind, &g, &by, via, note)).await;
    match res {
        Ok(Applied::Changed(act)) => json(SwitchOut {
            changed: true,
            grant,
            seq: Some(act.seq),
        }),
        Ok(Applied::NoOp) => json(SwitchOut {
            changed: false,
            grant,
            seq: None,
        }),
        Ok(Applied::Unavailable(why)) => unavailable(format!("acts ledger: {why}")),
        Ok(Applied::Conflict) => problem(
            ERR_CONFLICT,
            StatusCode::CONFLICT,
            "Conflict",
            "the acts ledger kept changing; try again",
        ),
        Err(_) => unavailable("the switch could not be recorded"),
    }
}

/// `POST /api/guest/pause`: NARROWING. Plain `auth_bearer`, no gate: a
/// request with no `Origin` (the CLI, an agent) is admitted, one that carries
/// an `Origin` must pass the gate's own origin check (an artifact page can
/// send a no-cors POST with its real origin; it must not reach this). `via`
/// is `spa` only when the FULL mutation verdict holds.
pub async fn pause(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response<Body> {
    if state.guest.is_off() {
        return disabled();
    }
    if let Err(e) = narrowing_origin(&state, &headers) {
        return e;
    }
    let rt = match runtime(&state) {
        Ok(rt) => Arc::clone(rt),
        Err(e) => return e,
    };
    let via = if guest_passes_mutation(&state, &headers, &identity).await {
        Via::Spa
    } else {
        Via::Api
    };
    switch(state, identity, rt, ActKind::Paused, via, body).await
}

/// `POST /api/guest/resume`: WIDENING. Behind the guest gate.
pub async fn resume(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response<Body> {
    if let Err(e) = guest_gate(&state, &headers, &identity).await {
        return e;
    }
    let rt = match runtime(&state) {
        Ok(rt) => Arc::clone(rt),
        Err(e) => return e,
    };
    switch(state, identity, rt, ActKind::Resumed, Via::Spa, body).await
}

// ---------------------------------------------------------------------------
// GAPI2: the operator decides on drops
// ---------------------------------------------------------------------------

const ERR_NOT_FOUND: &str = "urn:kb:errors:guest-drop-not-found";
const ERR_DROP_STATE: &str = "urn:kb:errors:guest-drop-state";
const ERR_DROP_GONE: &str = "urn:kb:errors:guest-drop-body-gone";
const ERR_BODY_CHANGED: &str = "urn:kb:errors:drop-body-changed";
const ERR_BODY_REFUSED: &str = "urn:kb:errors:drop-body-refused";
const ERR_TITLE_CHANGED: &str = "urn:kb:errors:drop-title-changed";
const ERR_PROMOTE_TARGET: &str = "urn:kb:errors:guest-promote-target";
const ERR_PROMOTE_PARTIAL: &str = "urn:kb:errors:guest-promote-partial";

/// Drops per list page: default and ceiling.
const DROPS_DEFAULT: usize = 50;
const DROPS_MAX: usize = 100;
/// Most tags an operator may add at promote.
const PROMOTE_TAGS_MAX: usize = 8;

/// The 503 details of the drop routes are FIXED sentences: the I/O error (it
/// can carry a daemon filesystem path) goes to the log, through the runtime's
/// limiter, never into an answer.
const WHY_STORE: &str = "the drop store could not be read";
const WHY_LEDGER: &str = "the acts ledger could not be read";
const WHY_WRITE: &str = "the corpus file could not be written";
const WHY_APPEND: &str = "the decision could not be recorded";

fn unavail(rt: &GuestRuntime, what: &'static str, err: &dyn std::fmt::Display) -> Fail {
    warn_limited(rt, what, "operator", err);
    Fail::Unavail(what.to_string())
}

fn store_unavailable(rt: &GuestRuntime, err: &dyn std::fmt::Display) -> Fail {
    unavail(rt, WHY_STORE, err)
}

/// The same, as a response (the two reads).
fn unavailable_why(
    rt: &GuestRuntime,
    what: &'static str,
    err: &dyn std::fmt::Display,
) -> Response<Body> {
    warn_limited(rt, what, "operator", err);
    unavailable(what)
}

fn not_found_problem() -> Response<Body> {
    problem(
        ERR_NOT_FOUND,
        StatusCode::NOT_FOUND,
        "Not Found",
        "no such drop",
    )
}

/// Run a mutation in a task of its own and wait for it. Dropping the returned
/// future (a client that hung up) drops the wait, never the task: whatever
/// guard the task holds is held until its work ends. A panicked task answers
/// `unavailable`.
async fn in_own_task<F>(work: F) -> Response<Body>
where
    F: std::future::Future<Output = Response<Body>> + Send + 'static,
{
    match tokio::spawn(work).await {
        Ok(resp) => resp,
        Err(_) => unavailable("the request could not be completed"),
    }
}

fn state_word(s: DropState) -> &'static str {
    match s {
        DropState::Pending => "pending",
        DropState::Promoted => "promoted",
        DropState::Rejected => "rejected",
        DropState::Withdrawn => "withdrawn",
    }
}

/// Why a decision on a drop was not made.
#[derive(Debug)]
enum Fail {
    /// The ledger does not know the drop (or its record is gone).
    NotFound,
    /// The drop is not in a state the move starts from.
    State(DropState),
    /// The body was purged: nothing to decide on.
    Gone,
    /// The text is not the text the operator was shown.
    Changed,
    /// The stored body no longer passes the drop rules.
    BodyRefused,
    /// The stored title would change on the way out.
    TitleChanged,
    /// The kb is not a promote target.
    Target,
    /// A file of an earlier, unfinished promote sits in another corpus.
    Partial(Unfinished),
    /// The same file, met by a reject: the text is in a corpus, so the drop
    /// cannot be ended until the operator finishes the promote or removes it.
    PartialReject(Unfinished),
    /// Something the daemon could not read or write; carries its own reason.
    Unavail(String),
    /// The ledger kept changing under the compare-and-append.
    Conflict,
}

impl Fail {
    fn response(self) -> Response<Body> {
        match self {
            Fail::NotFound => not_found_problem(),
            Fail::State(s) => problem(
                ERR_DROP_STATE,
                StatusCode::CONFLICT,
                "Conflict",
                format!("the drop is {}", state_word(s)),
            ),
            Fail::Gone => problem(
                ERR_DROP_GONE,
                StatusCode::GONE,
                "Gone",
                "the drop's body was purged: there is nothing to decide on",
            ),
            Fail::Changed => problem(
                ERR_BODY_CHANGED,
                StatusCode::PRECONDITION_FAILED,
                "Precondition Failed",
                "the drop's text is not the text that was shown: look at it again",
            ),
            Fail::BodyRefused => problem(
                ERR_BODY_REFUSED,
                StatusCode::CONFLICT,
                "Conflict",
                "the drop's stored text no longer passes the drop rules",
            ),
            Fail::TitleChanged => problem(
                ERR_TITLE_CHANGED,
                StatusCode::CONFLICT,
                "Conflict",
                "the drop's stored title is not the title the rules wrote",
            ),
            Fail::Target => problem(
                ERR_PROMOTE_TARGET,
                StatusCode::BAD_REQUEST,
                "Bad Request",
                "`kb` is not one of the drop's promote targets",
            ),
            Fail::Partial(u) => problem(
                ERR_PROMOTE_PARTIAL,
                StatusCode::CONFLICT,
                "Conflict",
                format!(
                    "an earlier promote of this drop wrote its file at `{}` in `{}` and did not finish: promote it there, or delete that file",
                    u.rel, u.kb
                ),
            ),
            Fail::PartialReject(u) => problem(
                ERR_PROMOTE_PARTIAL,
                StatusCode::CONFLICT,
                "Conflict",
                format!(
                    "an unfinished promote left this drop's text in `{}` at `{}`: promote it there to finish, or delete that file, then reject",
                    u.kb, u.rel
                ),
            ),
            Fail::Unavail(why) => unavailable(why),
            Fail::Conflict => problem(
                ERR_CONFLICT,
                StatusCode::CONFLICT,
                "Conflict",
                "the acts ledger kept changing; try again",
            ),
        }
    }
}

// --- an unfinished promote ----------------------------------------------------

/// Where a promote left the drop's text without recording its act.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Unfinished {
    pub kb: String,
    /// Corpus-relative path of the file.
    pub rel: String,
}

/// The capture directory of one configured corpus.
pub(crate) struct CaptureDir {
    kb: String,
    /// The configured directory, relative to the corpus root.
    rel_dir: String,
    /// Absolute.
    dir: PathBuf,
}

/// The capture directory of EVERY configured corpus (not only today's promote
/// targets: a corpus may have been removed from the targets, or re-floored,
/// since a promote wrote its file there). A directory that would leave its
/// corpus is skipped: capture never wrote there.
pub(crate) async fn capture_dirs(state: &KbHandles) -> Vec<CaptureDir> {
    let cfg = state.config.read().await;
    let mut out = Vec::new();
    for (name, ctx) in state.kbs.iter() {
        let Some(sec) = cfg.kb.get(name) else {
            continue;
        };
        let rel_dir = sec.resolved_capture_dir().to_string();
        if !capture_dir_ok(&rel_dir) {
            continue;
        }
        out.push(CaptureDir {
            kb: name.as_str().to_string(),
            dir: ctx.source_path.join(&rel_dir),
            rel_dir,
        });
    }
    out
}

/// Is the file `guest-drop-<id>.md` (what a promote writes) in the capture
/// directory of any of `dirs` other than corpus `except`? It only stats; it
/// never deletes. BLOCKING (a stat per corpus).
pub(crate) fn unfinished_promote(
    dirs: &[CaptureDir],
    id: &str,
    except: Option<&str>,
) -> Option<Unfinished> {
    if !drops::id_ok(id) {
        return None;
    }
    let file = format!(
        "{}.md",
        kb_core::capture::capture_slug_checked(&format!("guest-drop-{id}"))?
    );
    dirs.iter()
        .filter(|d| Some(d.kb.as_str()) != except)
        .find(|d| d.dir.join(&file).exists())
        .map(|d| Unfinished {
            kb: d.kb.clone(),
            rel: format!("{}/{}", d.rel_dir, file),
        })
}

// --- the promote targets ----------------------------------------------------

/// A corpus a drop may be promoted into.
#[derive(Serialize)]
struct Target {
    kb: String,
    capture_dir: String,
    /// Boundaries whose ceiling contains this kb: promoting here republishes
    /// the text to the links of those boundaries.
    readable_by: Vec<&'static str>,
    #[serde(skip)]
    source: PathBuf,
}

/// The promote floor: a corpus that may NEVER receive a drop, whatever the
/// operator asks. No config key waives it.
fn promote_floor_refuses(
    name: &str,
    memory_scope: bool,
    default_search_category: Option<&str>,
    files_kb: Option<&str>,
) -> bool {
    memory_scope
        || name.starts_with("memory")
        || name.starts_with("sessions")
        || default_search_category.is_some_and(|c| c.starts_with("memory"))
        || files_kb == Some(name)
}

/// A capture directory that stays inside the corpus: relative, no `..`.
fn capture_dir_ok(dir: &str) -> bool {
    !dir.is_empty()
        && FsPath::new(dir)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// Every corpus that maps `md` to the Markdown pipeline, except the floor.
async fn promote_targets(state: &KbHandles, rt: &GuestRuntime) -> Vec<Target> {
    let cfg = state.config.read().await;
    let files_kb = cfg.terminal.files_kb().map(str::to_string);
    let mut out = Vec::new();
    for (name, ctx) in state.kbs.iter() {
        let Some(sec) = cfg.kb.get(name) else {
            continue;
        };
        let n = name.as_str();
        let default_cat = ctx
            .default_search_category
            .as_deref()
            .or(sec.default_search_category.as_deref());
        if promote_floor_refuses(
            n,
            ctx.memory_scope.is_some() || sec.memory_scope.is_some(),
            default_cat,
            files_kb.as_deref(),
        ) {
            continue;
        }
        if ctx.ext_map.pipeline(FsPath::new("x.md")) != Some(Pipeline::Markdown) {
            continue;
        }
        let dir = sec.resolved_capture_dir().to_string();
        if !capture_dir_ok(&dir) {
            continue;
        }
        let mut readable_by = Vec::new();
        if state.reader.as_ref().is_some_and(|r| r.allowed.contains(n)) {
            readable_by.push("reader");
        }
        if rt.allowed.contains(n) {
            readable_by.push("guest");
        }
        out.push(Target {
            kb: n.to_string(),
            capture_dir: dir,
            readable_by,
            source: ctx.source_path.clone(),
        });
    }
    out
}

// --- reads --------------------------------------------------------------------

#[derive(Serialize)]
struct DecidedOut {
    at: i64,
    by: String,
    via: Via,
    /// The operator's own words on a reject (shown to the guest).
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

impl From<&Decided> for DecidedOut {
    fn from(d: &Decided) -> Self {
        Self {
            at: d.at,
            by: d.by.clone(),
            via: d.via,
            reason: d.reason.clone(),
        }
    }
}

#[derive(Serialize)]
struct PromotedOut {
    kb: Option<String>,
    rel: Option<String>,
    id: Option<String>,
}

/// One drop on the wire. `title`, `note` and `tags` are guest-authored: the
/// keys are ABSENT unless the request passed the gate's read rule.
#[derive(Serialize)]
struct DropOut {
    id: String,
    grant: String,
    grant_label: String,
    state: DropState,
    created: i64,
    bytes: u64,
    sha256: String,
    decided: Option<DecidedOut>,
    promoted: Option<PromotedOut>,
    rejected_via_api: bool,
    /// `live`, `expired`, `revoked`, `not-yet`, or `unknown` (no such record,
    /// or the store is unreadable). A pending drop of a dead grant is flagged
    /// here, never auto-rejected.
    grant_state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tags: Option<Vec<String>>,
}

/// An indexed drop joined with its derived status.
struct Row {
    id: String,
    ix: IndexedDrop,
    st: DropStatus,
}

fn build_out(
    row: &Row,
    meta: Option<&DropMeta>,
    records: Option<&[TokenRecord]>,
    now: i64,
    with_text: bool,
) -> DropOut {
    let rec = records.and_then(|r| r.iter().find(|x| x.id == row.ix.grant));
    DropOut {
        id: row.id.clone(),
        grant: row.ix.grant.clone(),
        grant_label: meta
            .map(|m| m.label.clone())
            .or_else(|| rec.map(|r| r.label.clone()))
            .unwrap_or_default(),
        state: row.st.state,
        created: row.ix.created,
        bytes: row.ix.bytes,
        sha256: row.ix.sha256.clone(),
        decided: row.st.decided.as_ref().map(DecidedOut::from),
        promoted: row.st.promoted.as_ref().map(|p| PromotedOut {
            kb: p.kb.clone(),
            rel: p.rel.clone(),
            id: p.id.clone(),
        }),
        rejected_via_api: row.st.rejected_via_api,
        grant_state: rec.map_or("unknown", |r| grant_state(r, now)),
        title: meta.filter(|_| with_text).map(|m| m.title.clone()),
        note: meta.filter(|_| with_text).and_then(|m| m.note.clone()),
        tags: meta.filter(|_| with_text).map(|m| m.tags.clone()),
    }
}

/// The indexed drops (optionally of one grant) the ledger view knows, with
/// their status. A drop the ledger does not know is not one.
fn indexed_rows(
    rt: &GuestRuntime,
    grant: Option<&str>,
    d: &Derived,
    want: Option<DropState>,
) -> Vec<Row> {
    let entries = {
        let ix = rt.drop_index.lock().unwrap_or_else(|e| e.into_inner());
        match grant {
            Some(g) => ix.of_grant(g),
            None => ix.all(),
        }
    };
    entries
        .into_iter()
        .filter_map(|(id, ix)| {
            let st = d.drops.get(&id)?.clone();
            want.is_none_or(|w| w == st.state)
                .then_some(Row { id, ix, st })
        })
        .collect()
}

struct DropsQuery {
    state: Option<DropState>,
    grant: Option<String>,
    cursor: Option<(i64, String)>,
    limit: usize,
}

fn parse_drops_query(raw: Option<&str>) -> Result<DropsQuery, String> {
    let mut q = DropsQuery {
        state: None,
        grant: None,
        cursor: None,
        limit: DROPS_DEFAULT,
    };
    let mut seen: Vec<String> = Vec::new();
    for (k, v) in form_urlencoded::parse(raw.unwrap_or("").as_bytes()) {
        let k = k.into_owned();
        let v = v.into_owned();
        if seen.contains(&k) {
            return Err(format!("`{k}` is given twice"));
        }
        seen.push(k.clone());
        match k.as_str() {
            "state" => {
                q.state = Some(match v.as_str() {
                    "pending" => DropState::Pending,
                    "promoted" => DropState::Promoted,
                    "rejected" => DropState::Rejected,
                    "withdrawn" => DropState::Withdrawn,
                    _ => {
                        return Err(
                            "`state` is pending, promoted, rejected or withdrawn".to_string()
                        )
                    }
                })
            }
            "grant" => {
                if !grant_id_ok(&v) {
                    return Err("`grant` is an 8-hex grant id".to_string());
                }
                q.grant = Some(v);
            }
            "cursor" => {
                let parsed = v
                    .split_once(':')
                    .and_then(|(c, id)| Some((c.parse::<i64>().ok()?, id.to_string())))
                    .filter(|(_, id)| drops::id_ok(id));
                q.cursor =
                    Some(parsed.ok_or_else(|| "`cursor` is not one this API gave".to_string())?);
            }
            "limit" => {
                let n = v
                    .parse::<usize>()
                    .map_err(|_| "`limit` is a number".to_string())?;
                if n == 0 || n > DROPS_MAX {
                    return Err(format!("`limit` is 1 to {DROPS_MAX}"));
                }
                q.limit = n;
            }
            other => return Err(format!("unknown parameter `{other}`")),
        }
    }
    Ok(q)
}

#[derive(Serialize)]
struct DropsPage {
    drops: Vec<DropOut>,
    next_cursor: Option<String>,
    head_seq: u64,
    /// `true` when this answer carries guest-authored text.
    text_included: bool,
}

/// `GET /api/guest/drops`: newest first. Plain `auth_bearer`; `title`, `note`
/// and `tags` only on a request that passes the gate's read rule.
pub async fn drops_list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response<Body> {
    let rt = match runtime(&state) {
        Ok(rt) => Arc::clone(rt),
        Err(e) => return e,
    };
    let q = match parse_drops_query(raw.as_deref()) {
        Ok(q) => q,
        Err(m) => return bad_request(m),
    };
    let with_text = guest_reads_text(&state, &headers, &identity).await;
    let d = rt.derived();
    if let Some(why) = &d.everything_paused {
        return unavailable_why(&rt, WHY_LEDGER, why);
    }
    let mut rows = indexed_rows(&rt, q.grant.as_deref(), &d, q.state);
    rows.sort_by(|a, b| (b.ix.created, &b.id).cmp(&(a.ix.created, &a.id)));
    if let Some((created, id)) = &q.cursor {
        rows.retain(|r| (r.ix.created, &r.id) < (*created, id));
    }
    let more = rows.len() > q.limit;
    rows.truncate(q.limit);
    let next_cursor = if more {
        rows.last().map(|r| format!("{}:{}", r.ix.created, r.id))
    } else {
        None
    };
    // Only this page's records are read from disk, behind the one operator
    // read permit.
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let gate = Arc::clone(&rt.operator_reads);
    let rt2 = Arc::clone(&rt);
    let metas = exclusive(&gate, move || {
        let store = rt2.drops.as_ref().map_err(|e| e.clone())?;
        Ok::<_, String>(
            ids.iter()
                .map(|id| store.meta(id).ok().flatten())
                .collect::<Vec<Option<DropMeta>>>(),
        )
    })
    .await;
    let metas = match metas {
        Some(Ok(m)) => m,
        Some(Err(why)) => return unavailable_why(&rt, WHY_STORE, &why),
        None => return unavailable(WHY_STORE),
    };
    let records = boundary::snapshot(&rt.store).await;
    let now = chrono::Utc::now().timestamp();
    let drops = rows
        .iter()
        .zip(metas.iter())
        .map(|(row, meta)| {
            build_out(
                row,
                meta.as_ref(),
                records.as_deref().map(|v| &v[..]),
                now,
                with_text,
            )
        })
        .collect();
    json(DropsPage {
        drops,
        next_cursor,
        head_seq: d.head,
        text_included: with_text,
    })
}

/// `GET /api/guest/drops/{id}` body: the record, plus (gated) the stored
/// Markdown, plus where it may be promoted.
#[derive(Serialize)]
struct DropDetail {
    #[serde(flatten)]
    record: DropOut,
    /// The stored Markdown, verbatim. Present only on a gated read, and never
    /// for a promoted drop (its body was deleted at promote).
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    promote_targets: Vec<Target>,
    /// Where an unfinished promote left this PENDING drop's text (no act was
    /// recorded): absent otherwise. A reject is refused while it exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    unfinished_promote: Option<Unfinished>,
    text_included: bool,
}

/// `GET /api/guest/drops/{id}`. Plain `auth_bearer`; text and body gated.
pub async fn drop_get(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    let rt = match runtime(&state) {
        Ok(rt) => Arc::clone(rt),
        Err(e) => return e,
    };
    if !drops::id_ok(&id) {
        return not_found_problem();
    }
    let with_text = guest_reads_text(&state, &headers, &identity).await;
    let d = rt.derived();
    if let Some(why) = &d.everything_paused {
        return unavailable_why(&rt, WHY_LEDGER, why);
    }
    let Some(st) = d.drops.get(&id).cloned() else {
        return not_found_problem();
    };
    let ix = rt
        .drop_index
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id);
    let read_body = with_text && st.state != DropState::Promoted;
    let pending = st.state == DropState::Pending;
    let dirs = capture_dirs(&state).await;
    let gate = Arc::clone(&rt.operator_reads);
    let (rt2, id2) = (Arc::clone(&rt), id.clone());
    let read = exclusive(&gate, move || {
        let store = rt2.drops.as_ref().map_err(|e| e.clone())?;
        let meta = store.meta(&id2).map_err(|e| e.to_string())?;
        let body = if read_body {
            store.body(&id2).map_err(|e| e.to_string())?
        } else {
            None
        };
        let unfinished = if pending {
            unfinished_promote(&dirs, &id2, None)
        } else {
            None
        };
        Ok::<_, String>((meta, body, unfinished))
    })
    .await;
    let (meta, body, unfinished) = match read {
        Some(Ok((Some(meta), body, unfinished))) => (meta, body, unfinished),
        Some(Ok((None, _, _))) => return not_found_problem(),
        Some(Err(why)) => return unavailable_why(&rt, WHY_STORE, &why),
        None => return unavailable(WHY_STORE),
    };
    // The record on disk is the authority for what the index may lack.
    let ix = ix.unwrap_or(IndexedDrop {
        grant: meta.grant.clone(),
        created: meta.created,
        sha256: meta.sha256.clone(),
        bytes: meta.bytes,
    });
    let row = Row {
        id: id.clone(),
        ix,
        st,
    };
    let records = boundary::snapshot(&rt.store).await;
    let now = chrono::Utc::now().timestamp();
    let record = build_out(
        &row,
        Some(&meta),
        records.as_deref().map(|v| &v[..]),
        now,
        with_text,
    );
    json(DropDetail {
        record,
        body,
        promote_targets: promote_targets(&state, &rt).await,
        unfinished_promote: unfinished,
        text_included: with_text,
    })
}

// --- reject and restore -------------------------------------------------------

/// A move a drop makes on the operator's word alone.
#[derive(Clone)]
enum Move {
    /// Narrowing; carries the operator's one-line reason (shown to the guest).
    Reject(Option<String>),
    /// Widening; the drop is pending again.
    Restore,
}

impl Move {
    fn kind(&self) -> ActKind {
        match self {
            Move::Reject(_) => ActKind::DropRejected,
            Move::Restore => ActKind::DropRestored,
        }
    }
    /// The state the drop ends in.
    fn after(&self) -> DropState {
        match self {
            Move::Reject(_) => DropState::Rejected,
            Move::Restore => DropState::Pending,
        }
    }
}

/// The grant of drop `id`: the index first, the record on disk when the index
/// has not caught up.
fn grant_of_drop(rt: &GuestRuntime, store: &DropStore, id: &str) -> Result<String, Fail> {
    if let Some(ix) = rt
        .drop_index
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
    {
        return Ok(ix.grant);
    }
    match store.meta(id) {
        Ok(Some(m)) => Ok(m.grant),
        Ok(None) => Err(Fail::NotFound),
        Err(e) => Err(store_unavailable(rt, &e)),
    }
}

/// The append reported a failure for a reject or restore. The ledger's own
/// doc says the act must be assumed to have happened or not: re-read. When the
/// drop is in the state the move leads to AND the newest row of that kind for
/// it is in the ledger, it landed: announce it once and answer as done.
/// Otherwise nothing happened. BLOCKING.
fn settle_move(
    state: &KbHandles,
    rt: &GuestRuntime,
    id: &str,
    mv: &Move,
    err: &dyn std::fmt::Display,
) -> Result<Act, Fail> {
    let d = rt.derived();
    let now_in_state =
        d.everything_paused.is_none() && d.drops.get(id).map(|s| s.state) == Some(mv.after());
    if now_in_state {
        if let Some(act) = landed_act(rt, mv.kind(), id) {
            on_act(state, &act);
            return Ok(act);
        }
    }
    Err(unavail(rt, WHY_APPEND, err))
}

/// Decide on ONE `rt.derived()` view and compare-and-append on its head; on a
/// moved head re-read and re-decide. BLOCKING; the caller holds `drops_lock`.
///
/// Crash analysis: the only write is the one act. A crash before it leaves the
/// drop as it was; a crash after it leaves the new state (the ledger IS the
/// state). Nothing else exists to repair.
fn move_blocking(
    state: &KbHandles,
    rt: &GuestRuntime,
    id: &str,
    mv: &Move,
    by: &str,
    via: Via,
    dirs: &[CaptureDir],
) -> Result<Act, Fail> {
    let store = rt.drops.as_ref().map_err(|e| store_unavailable(rt, e))?;
    for _ in 0..APPEND_TRIES {
        let d = rt.derived();
        if let Some(why) = d.everything_paused {
            return Err(unavail(rt, WHY_LEDGER, &why));
        }
        let st = d.drops.get(id).ok_or(Fail::NotFound)?;
        let want = match mv {
            Move::Reject(_) => DropState::Pending,
            Move::Restore => DropState::Rejected,
        };
        if st.state != want {
            return Err(Fail::State(st.state));
        }
        // A reject must not end a drop whose text an unfinished promote left in
        // a corpus: nobody would ever look at that file again.
        if matches!(mv, Move::Reject(_)) {
            if let Some(u) = unfinished_promote(dirs, id, None) {
                return Err(Fail::PartialReject(u));
            }
        }
        if matches!(mv, Move::Restore) && !rt.drops_dir.join(format!("{id}.md")).exists() {
            // Purged by the retention sweep: nothing to decide on.
            return Err(Fail::Gone);
        }
        let grant = grant_of_drop(rt, store, id)?;
        let mut n = NewAct::new(chrono::Utc::now().timestamp(), mv.kind(), by, via);
        n.grant = Some(grant);
        n.drop = Some(id.to_string());
        if let Move::Reject(reason) = mv {
            n.reason = reason.clone();
        }
        match rt.append_act_if(d.head, n) {
            Ok(act) => {
                on_act(state, &act);
                return Ok(act);
            }
            Err(Conflict::HeadMoved { .. }) => {}
            Err(Conflict::Failed(e)) => return settle_move(state, rt, id, mv, &e),
        }
    }
    Err(Fail::Conflict)
}

#[derive(Serialize)]
struct MoveOut {
    id: String,
    state: DropState,
    seq: u64,
}

/// The shared tail of reject and restore: the own task, the lock, the
/// shutdown check, the blocking decision.
async fn decide(
    state: Arc<KbHandles>,
    rt: Arc<GuestRuntime>,
    id: String,
    mv: Move,
    by: String,
    via: Via,
) -> Response<Body> {
    in_own_task(async move {
        let _drops = rt.drops_lock.lock().await;
        // A mutation admitted by a daemon that is shutting down does not act.
        if shutting_down(&state) {
            return unavailable("the daemon is shutting down");
        }
        let after = mv.after();
        // Read AFTER the lock: nothing decided before a wait is trusted after it.
        let dirs = capture_dirs(&state).await;
        let (st, r, did) = (Arc::clone(&state), Arc::clone(&rt), id.clone());
        let done =
            tokio::task::spawn_blocking(move || move_blocking(&st, &r, &did, &mv, &by, via, &dirs))
                .await;
        match done {
            Ok(Ok(act)) => json(MoveOut {
                id,
                state: after,
                seq: act.seq,
            }),
            Ok(Err(f)) => f.response(),
            Err(_) => unavailable("the decision could not be recorded"),
        }
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RejectReq {
    #[serde(default)]
    reason: Option<String>,
}

#[allow(clippy::result_large_err)]
fn parse_reject(body: &Bytes) -> Result<Option<String>, Response<Body>> {
    if body.len() > BODY_MAX {
        return Err(bad_request("request body over 4 KiB"));
    }
    let req: RejectReq = if body.iter().all(u8::is_ascii_whitespace) {
        RejectReq::default()
    } else {
        serde_json::from_slice(body)
            .map_err(|_| bad_request("body must be {\"reason\": string}"))?
    };
    Ok(req
        .reason
        .map(|r| clean_field(&r, 200))
        .filter(|r| !r.is_empty()))
}

/// `POST /api/guest/drops/{id}/reject {reason?}`: NARROWING. Plain
/// `auth_bearer` plus the Origin rule (an `Origin` that is not the app's own
/// is refused, a request with none is admitted). `via` is `spa` only when the
/// FULL mutation verdict holds, else `api` (the fold then marks the drop
/// "dismissed via the API", with a gated Restore). Pending only.
pub async fn reject(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Response<Body> {
    if state.guest.is_off() {
        return disabled();
    }
    if let Err(e) = narrowing_origin(&state, &headers) {
        return e;
    }
    let rt = match runtime(&state) {
        Ok(rt) => Arc::clone(rt),
        Err(e) => return e,
    };
    if !drops::id_ok(&id) {
        return not_found_problem();
    }
    let via = if guest_passes_mutation(&state, &headers, &identity).await {
        Via::Spa
    } else {
        Via::Api
    };
    let Ok(body) = body else {
        return bad_request("the request body could not be read (over the size limit?)");
    };
    let reason = match parse_reject(&body) {
        Ok(r) => r,
        Err(e) => return e,
    };
    decide(
        state,
        rt,
        id,
        Move::Reject(reason),
        identity.user.clone(),
        via,
    )
    .await
}

/// `POST /api/guest/drops/{id}/restore`: WIDENING, behind the guest gate. A
/// rejected drop is pending again; refused (410) when its body was purged.
pub async fn restore(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = guest_gate(&state, &headers, &identity).await {
        return e;
    }
    let rt = match runtime(&state) {
        Ok(rt) => Arc::clone(rt),
        Err(e) => return e,
    };
    if !drops::id_ok(&id) {
        return not_found_problem();
    }
    decide(
        state,
        rt,
        id,
        Move::Restore,
        identity.user.clone(),
        Via::Spa,
    )
    .await
}

// --- promote ------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PromoteReq {
    kb: String,
    sha256: String,
    #[serde(default)]
    tags: Vec<String>,
}

/// What a promote needs, validated.
struct PromoteIn {
    id: String,
    kb: String,
    sha256: String,
    /// The operator's extra tags, already slugified.
    tags: Vec<String>,
    by: String,
}

#[allow(clippy::result_large_err)]
fn parse_promote(body: &Bytes) -> Result<(String, String, Vec<String>), Response<Body>> {
    if body.len() > BODY_MAX {
        return Err(bad_request("request body over 4 KiB"));
    }
    let req: PromoteReq = serde_json::from_slice(body).map_err(|_| {
        bad_request("body must be {\"kb\": string, \"sha256\": string, \"tags\": [string]?}")
    })?;
    if !kb_name_ok(&req.kb) {
        return Err(bad_request("`kb` is not a kb name"));
    }
    let sha_ok = req.sha256.len() == 64
        && req
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !sha_ok {
        return Err(bad_request("`sha256` is 64 lowercase hex characters"));
    }
    if req.tags.len() > PROMOTE_TAGS_MAX {
        return Err(bad_request(format!(
            "at most {PROMOTE_TAGS_MAX} tags may be added"
        )));
    }
    let mut tags: Vec<String> = Vec::new();
    for t in &req.tags {
        let slug = kb_core::parser::slugify_tag(&clean_field(t, 64));
        if !slug.is_empty() && !tags.contains(&slug) {
            tags.push(slug);
        }
    }
    Ok((req.kb, req.sha256, tags))
}

/// The tags of the corpus file: `guest-drop`, the provenance tag derived from
/// `<label>-<grant id>-guest`, then the operator's own. (`capture` adds its
/// own `source:upload` and `from:<operator>`.)
fn promote_tags(label: &str, grant: &str, extra: &[String]) -> Vec<String> {
    let mut out = vec!["guest-drop".to_string()];
    let prov = kb_core::parser::slugify_tag(&format!("{label}-{grant}-guest"));
    for t in std::iter::once(prov).chain(extra.iter().cloned()) {
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// What a finished promote says.
struct PromoteOk {
    kb: String,
    rel: String,
    id: String,
    /// This call wrote the corpus file (the indexer is told about it).
    written: bool,
}

/// `compose_promoted`'s refusal, as the answer it is.
fn compose_failure(e: &kb_core::Error) -> Fail {
    match e {
        kb_core::Error::PreconditionFailed(_) => Fail::Changed,
        kb_core::Error::BadRequest(m) if m == "drop-title-changed" => Fail::TitleChanged,
        _ => Fail::BodyRefused,
    }
}

/// The body of a promoted drop is deleted (the record stays). A failure is
/// logged and left for a retry of the promote, which deletes it again.
fn delete_promoted_body(store: &DropStore, id: &str) {
    if let Err(e) = store.delete_body(id) {
        tracing::warn!(target: "kb_server::guest", drop_id = %id, error = %e, "a promoted drop's body could not be deleted; a retry of the promote deletes it");
    }
}

/// A promote of a drop that is already promoted: the same kb is the recorded
/// answer and writes nothing (a crash between the act and the body's deletion
/// left the body: this retry deletes it); another kb is a 409.
fn already_promoted(
    store: &DropStore,
    req: &PromoteIn,
    st: &DropStatus,
) -> Result<PromoteOk, Fail> {
    let Some(p) = st
        .promoted
        .as_ref()
        .filter(|p| p.kb.as_deref() == Some(req.kb.as_str()))
    else {
        return Err(Fail::State(DropState::Promoted));
    };
    delete_promoted_body(store, &req.id);
    Ok(PromoteOk {
        kb: req.kb.clone(),
        rel: p.rel.clone().unwrap_or_default(),
        id: p.id.clone().unwrap_or_default(),
        written: false,
    })
}

/// The append of `drop-promoted` reported a failure. Re-read: when the drop is
/// promoted into this kb and the act is in the ledger, it landed: announce it
/// once and finish (delete the body). Otherwise the corpus file STAYS and the
/// answer is the failure; a retry overwrites the file and appends (and until
/// then a reject or a withdraw of the drop is refused: [`unfinished_promote`]).
/// BLOCKING.
fn settle_promote(
    state: &KbHandles,
    rt: &GuestRuntime,
    store: &DropStore,
    req: &PromoteIn,
    written: &Written,
    err: &dyn std::fmt::Display,
) -> Result<PromoteOk, Fail> {
    let d = rt.derived();
    let landed = d.everything_paused.is_none()
        && d.drops.get(&req.id).is_some_and(|s| {
            s.state == DropState::Promoted
                && s.promoted
                    .as_ref()
                    .is_some_and(|p| p.kb.as_deref() == Some(req.kb.as_str()))
        });
    if landed {
        if let Some(act) = landed_act(rt, ActKind::DropPromoted, &req.id) {
            on_act(state, &act);
        }
        delete_promoted_body(store, &req.id);
        return Ok(PromoteOk {
            kb: req.kb.clone(),
            rel: written.rel.clone(),
            id: written.id.clone(),
            written: true,
        });
    }
    Err(unavail(rt, WHY_APPEND, err))
}

/// The corpus file one promote wrote, and the record it came from.
struct Written {
    rel: String,
    id: String,
    meta: DropMeta,
}

/// The `drop-promoted` act for what was written.
fn promoted_act(req: &PromoteIn, w: &Written) -> NewAct {
    let mut n = NewAct::new(
        chrono::Utc::now().timestamp(),
        ActKind::DropPromoted,
        &req.by,
        Via::Spa,
    );
    n.grant = Some(w.meta.grant.clone());
    n.drop = Some(req.id.clone());
    n.kb = Some(req.kb.clone());
    n.rel = Some(w.rel.clone());
    n.id = Some(w.id.clone());
    n.sha256 = Some(w.meta.sha256.clone());
    n.bytes = Some(w.meta.bytes);
    n
}

/// The promote proper. BLOCKING; the caller holds `drops_lock`. For each step,
/// what a crash right after it leaves, and which retry repairs it:
///
/// 1. DECIDE (one derived view: pending, kb is a target, no unfinished file in
///    another corpus, hashes agree, the body passes the CURRENT rules): nothing
///    written. Nothing to repair.
/// 2. THE CORPUS FILE (`capture`, stable name `guest-drop-<id>`): the file is
///    in the corpus and the ledger says the drop is still pending. A retry of
///    the same promote overwrites the same file (same name) and goes on to step
///    3; a promote into ANOTHER kb is refused (`guest-promote-partial`) while
///    that file exists in any configured corpus. A REJECT of the drop is
///    refused the same way, and so is the guest's own withdraw, so the file
///    cannot be left behind by a drop that was ended: the operator finishes
///    the promote or deletes the file (this unit never deletes a corpus file).
/// 3. THE ACT (`drop-promoted`, compare-and-append on the view of step 1): the
///    ledger says promoted and the body is still on disk. A retry of the
///    promote is the recorded answer (200) and deletes the body (step 4), and
///    the daemon's retention sweep deletes it too. An append that returned an
///    error may have landed: [`settle_promote`] reads the ledger and answers
///    what it says. A moved head re-decides from step 1 (same file name, so
///    step 2 overwrites rather than duplicates); every transition of a drop
///    takes `drops_lock`, which the caller holds, so a moved head can only be
///    an unrelated act. After [`APPEND_TRIES`] the act is appended
///    UNCONDITIONALLY (the drop is re-read once more and must still be
///    pending): the loop never gives up with the file on disk and no act.
/// 4. THE BODY DELETE (the record stays, so the index stays right): the drop
///    is promoted and its body lingers. A retry, or the sweep, deletes it.
fn promote_blocking(
    state: &KbHandles,
    rt: &GuestRuntime,
    req: &PromoteIn,
    targets: &[Target],
    dirs: &[CaptureDir],
) -> Result<PromoteOk, Fail> {
    let store = rt.drops.as_ref().map_err(|e| store_unavailable(rt, e))?;
    let stable = format!("guest-drop-{}", req.id);
    kb_core::capture::capture_slug_checked(&stable)
        .ok_or_else(|| Fail::Unavail("the drop's file name is empty".into()))?;
    let mut written: Option<Written> = None;
    for _ in 0..APPEND_TRIES {
        // 1. one view, one decision.
        let d = rt.derived();
        if let Some(why) = d.everything_paused {
            return Err(unavail(rt, WHY_LEDGER, &why));
        }
        let st = d.drops.get(&req.id).ok_or(Fail::NotFound)?;
        match st.state {
            DropState::Pending => {}
            DropState::Promoted => return already_promoted(store, req, st),
            other => return Err(Fail::State(other)),
        }
        let target = targets
            .iter()
            .find(|t| t.kb == req.kb)
            .ok_or(Fail::Target)?;
        let meta = match store.meta(&req.id) {
            Ok(Some(m)) => m,
            Ok(None) => return Err(Fail::NotFound),
            Err(e) => return Err(store_unavailable(rt, &e)),
        };
        // Compare-and-set: the operator looked at THIS text.
        if meta.sha256 != req.sha256 {
            return Err(Fail::Changed);
        }
        let body = match store.body(&req.id) {
            Ok(Some(b)) => b,
            Ok(None) => return Err(Fail::Gone),
            Err(e) => return Err(store_unavailable(rt, &e)),
        };
        // The stored body hashes to the record's hash, and still passes the
        // CURRENT rules; the file is exactly this output.
        let composed = drops::compose_promoted(&meta, &body).map_err(|e| compose_failure(&e))?;
        // An earlier promote's file in ANY other configured corpus.
        if let Some(u) = unfinished_promote(dirs, &req.id, Some(&req.kb)) {
            return Err(Fail::Partial(u));
        }
        // 2. the corpus file.
        let tags = promote_tags(&meta.label, &meta.grant, &req.tags);
        let out = kb_core::capture::capture(kb_core::capture::CaptureInput {
            source_root: &target.source,
            capture_dir: &target.capture_dir,
            pipeline: Pipeline::Markdown,
            ext: "md",
            bytes: composed.as_bytes(),
            original_filename: None,
            title: None,
            tags: &tags,
            from: &req.by,
            // Markdown has no sanitize switch: the control is the re-judgement
            // `compose_promoted` just made.
            sanitize: false,
            url: None,
            stable_name: Some(&stable),
            session_id: None,
            expires_at: None,
            category: None,
        })
        .map_err(|e| unavail(rt, WHY_WRITE, &e))?;
        let w = Written {
            rel: out.source_relative,
            id: out.id,
            meta,
        };
        // 3. the act.
        let res = rt.append_act_if(d.head, promoted_act(req, &w));
        match res {
            Ok(act) => return finish_promote(state, store, req, &act, w),
            Err(Conflict::HeadMoved { .. }) => written = Some(w),
            Err(Conflict::Failed(e)) => return settle_promote(state, rt, store, req, &w, &e),
        }
    }
    // The head kept moving. The file is on disk, so give up on the condition,
    // not on the act: re-read once more and, if the drop is still pending,
    // append unconditionally (as a pause does).
    let Some(w) = written else {
        return Err(Fail::Conflict);
    };
    let d = rt.derived();
    if let Some(why) = d.everything_paused {
        return Err(unavail(rt, WHY_LEDGER, &why));
    }
    match d.drops.get(&req.id).map(|s| s.state) {
        Some(DropState::Pending) => {}
        Some(DropState::Promoted) => {
            let st = d.drops.get(&req.id).ok_or(Fail::NotFound)?;
            return already_promoted(store, req, st);
        }
        Some(other) => return Err(Fail::State(other)),
        None => return Err(Fail::NotFound),
    }
    match rt.append_act(promoted_act(req, &w)) {
        Ok(act) => finish_promote(state, store, req, &act, w),
        Err(e) => settle_promote(state, rt, store, req, &w, &e),
    }
}

/// The act is in the ledger: announce it and delete the body (step 4).
fn finish_promote(
    state: &KbHandles,
    store: &DropStore,
    req: &PromoteIn,
    act: &Act,
    w: Written,
) -> Result<PromoteOk, Fail> {
    on_act(state, act);
    delete_promoted_body(store, &req.id);
    Ok(PromoteOk {
        kb: req.kb.clone(),
        rel: w.rel,
        id: w.id,
        written: true,
    })
}

#[derive(Serialize)]
struct PromoteOut {
    kb: String,
    rel: String,
    id: String,
}

/// Release `guard`, THEN await `then`. The promote's guard ends when its
/// blocking work ends: the indexer send that follows is back-pressured (an
/// unbounded wait on a busy indexer) and must never be waited out holding the
/// lock every guest drop call and the retention sweep take.
async fn release_then<G>(guard: G, then: impl std::future::Future<Output = ()>) {
    drop(guard);
    then.await;
}

/// `POST /api/guest/drops/{id}/promote {kb, sha256, tags?}`: WIDENING, behind
/// the guest gate. THE one door through which a drop's text becomes corpus
/// text: the text the operator was shown (its `sha256`), re-judged by the
/// current rules, composed by [`drops::compose_promoted`] and written by
/// `kb_core::capture::capture`.
pub async fn promote(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Response<Body> {
    if let Err(e) = guest_gate(&state, &headers, &identity).await {
        return e;
    }
    let rt = match runtime(&state) {
        Ok(rt) => Arc::clone(rt),
        Err(e) => return e,
    };
    if !drops::id_ok(&id) {
        return not_found_problem();
    }
    let Ok(body) = body else {
        return bad_request("the request body could not be read (over the size limit?)");
    };
    let (kb, sha256, tags) = match parse_promote(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let req = PromoteIn {
        id,
        kb,
        sha256,
        tags,
        by: identity.user.clone(),
    };
    in_own_task(async move {
        let guard = rt.drops_lock.lock().await;
        if shutting_down(&state) {
            return unavailable("the daemon is shutting down");
        }
        // Read AFTER the lock: nothing decided before a wait is trusted after it.
        let targets = promote_targets(&state, &rt).await;
        let dirs = capture_dirs(&state).await;
        let (st, r) = (Arc::clone(&state), Arc::clone(&rt));
        let done =
            tokio::task::spawn_blocking(move || promote_blocking(&st, &r, &req, &targets, &dirs))
                .await;
        let res = match done {
            Ok(v) => v,
            Err(_) => return unavailable("the promote could not be recorded"),
        };
        match res {
            Ok(ok) => {
                // The watcher can miss a file born in a young directory: hand
                // the path to the indexer ourselves (as the desk does), after
                // the lock is released.
                let sink = if ok.written {
                    state
                        .kbs
                        .iter()
                        .find(|(k, _)| k.as_str() == ok.kb)
                        .map(|(_, ctx)| (ctx.ingest.clone(), ctx.source_path.join(&ok.rel)))
                } else {
                    None
                };
                release_then(guard, async move {
                    if let Some((ingest, path)) = sink {
                        ingest
                            .send(kb_core::indexer::WatchKind::Modified, path, false)
                            .await;
                    }
                })
                .await;
                json(PromoteOut {
                    kb: ok.kb,
                    rel: ok.rel,
                    id: ok.id,
                })
            }
            Err(f) => f.response(),
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_query_rejects_what_it_does_not_know_and_what_is_out_of_range() {
        assert!(parse_log_query(None).is_ok());
        for bad in [
            "kind=nope",
            "grant=XYZ",
            "grant=abcd123",
            "status=6",
            "status=4xx",
            "cursor=-1",
            "cursor=x",
            "limit=0",
            "limit=201",
            "limit=x",
            "colour=red",
            "kb=a/b",
            "limit=1&limit=2",
            "kind=acts&status=4",
        ] {
            assert!(parse_log_query(Some(bad)).is_err(), "{bad} must be refused");
        }
        let q = parse_log_query(Some("kind=acts&limit=200&cursor=7&grant=abcd1234")).unwrap();
        assert!(q.kind == LogKind::Acts && q.limit == 200 && q.cursor == Some(7));
    }

    #[test]
    fn an_access_row_without_the_gate_has_no_q_and_keeps_its_length() {
        let row = |q: Option<&str>, q_len: Option<u64>| AccessRow {
            seq: 1,
            at: 1,
            grant: "abcd1234".into(),
            verb: Verb::Search,
            kb: None,
            doc: None,
            rel: None,
            rev: None,
            offset: None,
            limit: None,
            doc_bytes: None,
            bytes_out: 0,
            q: q.map(str::to_string),
            q_len,
            hits: None,
            hit_ids: None,
            status: 200,
            code: None,
            net: "n".into(),
        };
        let plain =
            serde_json::to_value(AccessOut::from_row(row(Some("zebrafish"), None), false)).unwrap();
        assert!(plain.get("q").is_none());
        assert_eq!(plain["q_len"], 9);
        let gated =
            serde_json::to_value(AccessOut::from_row(row(Some("zebrafish"), None), true)).unwrap();
        assert_eq!(gated["q"], "zebrafish");
        // a probing row has no q at all: its stored length survives either way
        let probe = serde_json::to_value(AccessOut::from_row(row(None, Some(14)), true)).unwrap();
        assert!(probe.get("q").is_none());
        assert_eq!(probe["q_len"], 14);
    }

    #[test]
    fn a_future_created_record_is_not_called_live() {
        let now = 1_000_000;
        let mut rec = TokenRecord {
            schema: String::new(),
            id: "abcd1234".into(),
            label: "l".into(),
            sha256: String::new(),
            kbs: Vec::new(),
            created: now - 10,
            expires: now + 1_000,
            revoked: false,
            revoked_at: None,
            comments: false,
            reads_as: None,
            drop: false,
            sessions: false,
        };
        assert_eq!(grant_state(&rec, now), "live");
        rec.created = now + 3_600;
        assert_eq!(grant_state(&rec, now), "not-yet");
        rec.created = now - 10;
        rec.expires = now - 1;
        assert_eq!(grant_state(&rec, now), "expired");
        rec.revoked = true;
        assert_eq!(grant_state(&rec, now), "revoked");
    }

    #[test]
    fn the_wire_withholds_the_fields_of_a_newer_binary() {
        let mut a = Act {
            seq: 3,
            at: 1,
            kind: ActKind::Paused,
            by: "op".into(),
            via: Via::Api,
            grant: Some("abcd1234".into()),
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
        };
        a.extra
            .insert("future".into(), serde_json::Value::String("text".into()));
        let v = serde_json::to_value(ActOut::from(a)).unwrap();
        assert!(v.get("future").is_none());
        assert_eq!(v["kind"], "paused");
    }

    #[test]
    fn a_failed_append_is_settled_by_whether_the_newest_row_is_ours() {
        let act = |seq: u64, kind: ActKind, grant: &str| Act {
            seq,
            at: 1,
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
        };
        let rows = vec![
            act(1, ActKind::Paused, "aaaaaaaa"),
            act(2, ActKind::Resumed, "aaaaaaaa"),
        ];
        assert_eq!(
            newest_if_ours(&rows, ActKind::Resumed, "aaaaaaaa").map(|a| a.seq),
            Some(2)
        );
        assert!(newest_if_ours(&rows, ActKind::Paused, "aaaaaaaa").is_none());
        assert!(newest_if_ours(&rows, ActKind::Resumed, "bbbbbbbb").is_none());
        assert!(newest_if_ours(&[], ActKind::Resumed, "*").is_none());
    }

    #[tokio::test]
    async fn at_most_one_operator_disk_read_runs_at_a_time() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let gate = Arc::new(Semaphore::new(1));
        let inflight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..6 {
            let (gate, inflight, peak) = (gate.clone(), inflight.clone(), peak.clone());
            tasks.push(tokio::spawn(async move {
                exclusive(&gate, move || {
                    let now = inflight.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    inflight.fetch_sub(1, Ordering::SeqCst);
                })
                .await
            }));
        }
        for t in tasks {
            assert!(t.await.unwrap().is_some());
        }
        assert_eq!(peak.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_abandoned_waiter_starts_no_scan() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let gate = Arc::new(Semaphore::new(1));
        let held = gate.clone().acquire_owned().await.unwrap();
        let ran = Arc::new(AtomicUsize::new(0));
        let r = ran.clone();
        let g = gate.clone();
        let waiter = tokio::spawn(async move {
            exclusive(&g, move || {
                r.fetch_add(1, Ordering::SeqCst);
            })
            .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        waiter.abort();
        drop(held);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(ran.load(Ordering::SeqCst), 0, "a dropped waiter scanned");
        assert_eq!(gate.available_permits(), 1);
    }

    // ----- GAPI2 -----

    #[tokio::test]
    async fn a_mutation_task_keeps_its_lock_until_its_work_ends_though_its_client_stops_waiting() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let stage = Arc::new(AtomicUsize::new(0));
        let (l, s) = (lock.clone(), stage.clone());
        let client = in_own_task(async move {
            let _held = l.lock().await;
            s.store(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(200)).await;
            s.store(2, Ordering::SeqCst);
            Response::new(Body::empty())
        });
        // The client gives up while the work is in its middle.
        assert!(tokio::time::timeout(Duration::from_millis(40), client)
            .await
            .is_err());
        assert_eq!(stage.load(Ordering::SeqCst), 1, "the work had not started");
        assert!(
            lock.try_lock().is_err(),
            "the lock was released while the work was still running"
        );
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(
            stage.load(Ordering::SeqCst),
            2,
            "the work did not run to its end after its client left"
        );
        assert!(lock.try_lock().is_ok(), "the lock outlived the work");
    }

    /// P2. The promote's lock is released BEFORE the back-pressured indexer
    /// send is waited on: while `then` never completes, the lock is free. Put
    /// the `drop(guard)` after `then.await` and `try_lock` fails.
    #[tokio::test]
    async fn the_drops_lock_is_free_while_the_indexer_send_waits() {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let guard = lock.clone().lock_owned().await;
        let probe = lock.clone();
        let waiting = tokio::spawn(release_then(guard, async {
            std::future::pending::<()>().await;
        }));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            probe.try_lock().is_ok(),
            "the lock was held across the indexer send"
        );
        waiting.abort();
    }

    /// P1. `unfinished_promote` finds the file in any configured corpus, never
    /// the one it is told to skip, and only stats (the file is still there).
    /// Ignore `except` or look only at one corpus and a case below flips.
    #[test]
    fn an_unfinished_promote_is_found_in_any_corpus_except_the_one_named() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = |name: &str| {
            let p = tmp.path().join(name).join("capture");
            std::fs::create_dir_all(&p).unwrap();
            CaptureDir {
                kb: name.to_string(),
                rel_dir: "capture".to_string(),
                dir: p,
            }
        };
        let dirs = vec![dir("a"), dir("b")];
        assert!(unfinished_promote(&dirs, "d-0123abcd", None).is_none());
        std::fs::write(dirs[1].dir.join("guest-drop-d-0123abcd.md"), "x").unwrap();
        let u = unfinished_promote(&dirs, "d-0123abcd", None).unwrap();
        assert_eq!(
            (u.kb.as_str(), u.rel.as_str()),
            ("b", "capture/guest-drop-d-0123abcd.md")
        );
        assert!(unfinished_promote(&dirs, "d-0123abcd", Some("b")).is_none());
        assert!(unfinished_promote(&dirs, "d-0123abcd", Some("a")).is_some());
        assert!(unfinished_promote(&dirs, "d-00000000", None).is_none());
        assert!(unfinished_promote(&dirs, "../x", None).is_none());
        assert!(dirs[1].dir.join("guest-drop-d-0123abcd.md").exists());
    }

    #[tokio::test]
    async fn a_panicked_mutation_task_answers_unavailable() {
        let r = in_own_task(async { panic!("boom") }).await;
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn the_promote_floor_refuses_memory_sessions_and_the_files_corpus_and_nothing_else() {
        // (name, memory_scope, default category, files kb) -> refused
        type Case = (
            &'static str,
            bool,
            Option<&'static str>,
            Option<&'static str>,
            bool,
        );
        let cases: [Case; 9] = [
            ("notes", false, None, None, false),
            ("notes", true, None, None, true),
            ("memory-global", false, None, None, true),
            ("memory", false, None, None, true),
            ("sessions-claude", false, None, None, true),
            ("notes", false, Some("memory-session"), None, true),
            ("notes", false, Some("capture"), None, false),
            ("uploads", false, None, Some("uploads"), true),
            ("notes", false, None, Some("uploads"), false),
        ];
        for (name, mem, cat, files, refused) in cases {
            assert_eq!(
                promote_floor_refuses(name, mem, cat, files),
                refused,
                "{name} {mem} {cat:?} {files:?}"
            );
        }
    }

    #[test]
    fn a_capture_directory_must_stay_inside_the_corpus() {
        for ok in ["capture", "inbox/staged", "a/b/c"] {
            assert!(capture_dir_ok(ok), "{ok}");
        }
        for bad in ["", "/etc", "../x", "a/../../x", "./", "/"] {
            assert!(!capture_dir_ok(bad), "{bad}");
        }
    }

    #[test]
    fn promote_tags_are_the_two_daemon_tags_then_the_operators_own_without_repeats() {
        let extra = vec!["review".to_string(), "guest-drop".to_string()];
        assert_eq!(
            promote_tags("Agent One", "abcd1234", &extra),
            vec!["guest-drop", "agent-one-abcd1234-guest", "review"]
        );
        assert_eq!(
            promote_tags("", "abcd1234", &[]),
            vec!["guest-drop", "abcd1234-guest"]
        );
    }

    #[test]
    fn a_drops_query_rejects_what_it_does_not_know_and_what_is_out_of_range() {
        assert!(parse_drops_query(None).is_ok());
        for bad in [
            "state=maybe",
            "grant=XYZ",
            "limit=0",
            "limit=101",
            "limit=x",
            "cursor=nope",
            "cursor=5:not-an-id",
            "colour=red",
            "state=pending&state=rejected",
        ] {
            assert!(
                parse_drops_query(Some(bad)).is_err(),
                "{bad} must be refused"
            );
        }
        let q = parse_drops_query(Some(
            "state=rejected&grant=abcd1234&limit=100&cursor=12:d-0123abcd",
        ))
        .unwrap();
        assert!(q.state == Some(DropState::Rejected) && q.limit == 100);
        assert_eq!(q.cursor, Some((12, "d-0123abcd".to_string())));
    }

    #[test]
    fn a_promote_request_is_strict_about_its_fields_and_slugifies_the_operators_tags() {
        let sha = "a".repeat(64);
        #[allow(clippy::result_large_err)]
        let ok = |json: String| parse_promote(&Bytes::from(json));
        let (kb, h, tags) = ok(format!(
            "{{\"kb\":\"notes\",\"sha256\":\"{sha}\",\"tags\":[\" Big Idea \",\"big-idea\",\"\"]}}"
        ))
        .unwrap();
        assert_eq!((kb.as_str(), h.as_str()), ("notes", sha.as_str()));
        assert_eq!(tags, vec!["big-idea"]);
        for bad in [
            r#"{"kb":"notes"}"#.to_string(),
            format!("{{\"kb\":\"a/b\",\"sha256\":\"{sha}\"}}"),
            format!("{{\"kb\":\"notes\",\"sha256\":\"{}\"}}", "A".repeat(64)),
            r#"{"kb":"notes","sha256":"abc"}"#.to_string(),
            format!("{{\"kb\":\"notes\",\"sha256\":\"{sha}\",\"extra\":1}}"),
            format!(
                "{{\"kb\":\"notes\",\"sha256\":\"{sha}\",\"tags\":[{}]}}",
                (0..9)
                    .map(|i| format!("\"t{i}\""))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        ] {
            assert!(ok(bad.clone()).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn compose_promoted_refusals_map_to_their_own_answers() {
        use kb_core::Error;
        assert!(matches!(
            compose_failure(&Error::PreconditionFailed("drop-body-changed".into())),
            Fail::Changed
        ));
        assert!(matches!(
            compose_failure(&Error::BadRequest("drop-title-changed".into())),
            Fail::TitleChanged
        ));
        assert!(matches!(
            compose_failure(&Error::BadRequest("drop-body-refused".into())),
            Fail::BodyRefused
        ));
        assert_eq!(Fail::Changed.response().status(), 412);
        assert_eq!(Fail::Gone.response().status(), 410);
        assert_eq!(Fail::State(DropState::Rejected).response().status(), 409);
        assert_eq!(Fail::Target.response().status(), 400);
        assert_eq!(Fail::NotFound.response().status(), 404);
    }
}
