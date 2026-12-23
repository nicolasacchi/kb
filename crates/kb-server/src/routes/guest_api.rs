//! The operator's view of the guest tier (GAPI1): `/api/guest` (overview),
//! `/api/guest/log`, `POST /api/guest/pause` and `POST /api/guest/resume`.
//! All four ride the `/api` nest, so `auth_bearer` and `host_guard` apply;
//! none of them is reachable on the guest or the reader Host (those are
//! diverted or refused before `/api`).
//!
//! * `[guest]` absent or off ([`GuestMount::Off`]): EVERY route answers a
//!   bodiless 404 with no header naming the feature, and creates nothing.
//! * Enabled but refused at boot ([`GuestMount::Unmounted`]): the overview
//!   says so (`state: "unmounted"` plus the problems); the other routes answer
//!   a 409 problem.
//!
//! PAUSE NARROWS and rides plain `auth_bearer`; RESUME WIDENS and is behind
//! the guest gate ([`guest_gate`](super::guest_gate::guest_gate)). Never the
//! other way round.
//!
//! GUEST-AUTHORED TEXT. The only text a guest chooses that reaches this API is
//! an access row's query `q`. It is returned only when
//! [`guest_reads_text`] says the request passed the gate's read rule; any
//! other read gets the row without `q` and with `q_len`. The acts ledger
//! carries no guest-authored field (its fields are ids, hashes, sizes, the
//! operator's own words and daemon reasons); `extra`, the bag of fields a newer
//! binary may have written, is withheld because nothing says what it holds.
//! The overview holds no guest-authored text at all (a grant's label is the
//! operator's own word).
//!
//! The acts ledger is appended to ONLY through `GuestRuntime::append_act_if`
//! followed by [`on_act`], in one blocking closure ([`apply`]): `on_act`
//! rebuilds the budget on a resume, which scans the access log. These routes
//! never take a grant's call lock and never touch the two pre-auth answers of
//! the guest Host. A GET emits nothing; each append emits exactly one
//! `guest.updated` (through `on_act`).

use crate::guest_runtime::{GuestMount, GuestRuntime};
use crate::middleware::Identity;
use crate::routes::boundary::{self, grant};
use crate::routes::guest::on_act;
use crate::routes::guest_gate::{
    guest_gate, guest_passes_mutation, guest_reads_text, narrowing_origin,
};
use crate::routes::reader::kb_name_ok;
use crate::state::KbHandles;
use crate::terminal::gate::{disabled, Problem as GateProblem};
use axum::{
    body::{Body, Bytes},
    extract::{rejection::BytesRejection, RawQuery, State},
    http::{header, HeaderMap, HeaderValue, Response, StatusCode},
    response::IntoResponse,
    Extension, Json,
};
use kb_core::guest::access::{AccessRow, Filter, NetSeen, Verb};
use kb_core::guest::acts::{Act, ActKind, Conflict, DropState, NewAct, PauseMark, Via};
use kb_core::guest::clean_field;
use kb_core::reader_tokens::{self, TokenRecord};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
            drop: false,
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
}
