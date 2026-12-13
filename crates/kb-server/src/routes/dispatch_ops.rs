//! kbt2 DISP14 (sessctl unit U1.4) -- the OPERATOR-ONLY write routes of the
//! `kb-dispatch/1` ledger, plus the one policy read the board needs.
//!
//! Routes (all under `/api`):
//!
//! - `POST /dispatch/{id}/approve`, `POST /dispatch/{id}/deny`
//! - `POST /dispatch/pause`, `POST /dispatch/resume`
//! - `POST /dispatch/hands-off` (`{session_id, on}`)
//! - `POST /dispatch/{root}/stop-chain`
//! - `GET  /dispatch/policy` (paused flag + hands-off sessions; a read, so it
//!   rides the same admission as the other dispatch reads and is NOT gated)
//!
//! What makes these routes different from the read routes:
//!
//! - Every mutation runs the terminal-tier [`gate`] IN THE HANDLER, unchanged:
//!   exact Origin (absent fails closed), `X-Kb-Intent: terminal`, token
//!   callers refused, no loopback bypass. `[dispatch] enabled = false` is
//!   checked FIRST and answers a bodiless 404 before the ledger is opened
//!   (no `dispatch/` directory is created). The gate also requires
//!   `[terminal] enabled`, so with the terminal tier off these routes are
//!   404 even when dispatch is on.
//! - THIS module is the ONLY place `Kind::Approve` is written. The ledger
//!   alone cannot tell an operator approve from an agent's (an approve row
//!   is just a row), so the ROUTE layer is the guard: no agent-reachable
//!   route may write one. A source-scan test pins it.
//! - Each appended row has `from.kind = operator`, `strength = operator`,
//!   and fires `dispatch.updated` once through
//!   [`dispatch_api::emit_updated`] (ids and state only, no text).
//! - Nothing here delivers text to a terminal. Approving only appends the
//!   row; delivery is wired elsewhere. Stopping a chain appends `stop` rows,
//!   which cancel acts that have NOT been delivered; a delivered act is not
//!   killed.

use crate::middleware::Identity;
use crate::routes::dispatch_api::{self, build_list, build_show, Filters, LIST_MAX};
use crate::state::KbHandles;
use crate::terminal::gate::gate;
use axum::{
    body::{Body, Bytes},
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, Response, StatusCode},
    response::IntoResponse,
    Extension, Json,
};
use kb_core::dispatch::{Actor, Consent, FromKind, Kind, NewRow, Row, Strength, Target, MAX_DEPTH};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Largest `hands-off` request body, in bytes.
const BODY_MAX: usize = 4096;
/// Longest accepted session id, in bytes.
const SESSION_ID_MAX: usize = 128;

// ---------------------------------------------------------------------------
// Wire
// ---------------------------------------------------------------------------

/// The 200 body of every mutation: the ids of the rows appended (empty for a
/// no-op) and, where it helps the caller, a state word.
#[derive(Debug, Clone, Serialize)]
pub struct OpsWire {
    pub ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// `GET /api/dispatch/policy`.
#[derive(Debug, Clone, Serialize)]
pub struct PolicyWire {
    pub paused: bool,
    /// Sessions currently hands-off, sorted.
    pub hands_off: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HandsOffReq {
    session_id: String,
    on: bool,
}

#[derive(Serialize)]
struct Problem {
    #[serde(rename = "type")]
    type_: String,
    title: &'static str,
    status: u16,
    detail: String,
    code: &'static str,
}

fn problem(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Response<Body> {
    let body = Problem {
        type_: format!("urn:kb:errors:{code}"),
        title: status.canonical_reason().unwrap_or("Error"),
        status: status.as_u16(),
        detail: format!("{code}: {}", detail.into()),
        code,
    };
    let mut resp = (status, Json(body)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn ok(body: OpsWire) -> Response<Body> {
    let mut resp = (StatusCode::OK, Json(body)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// The empty 404 an unknown route gives.
fn disabled_404() -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::NOT_FOUND;
    resp
}

// ---------------------------------------------------------------------------
// Shared steps
// ---------------------------------------------------------------------------

/// `[dispatch] enabled` first (bodiless 404, before anything is opened), then
/// the terminal-tier gate, unchanged.
async fn operator_gate(
    state: &Arc<KbHandles>,
    headers: &HeaderMap,
    identity: &Identity,
) -> Result<(), Response<Body>> {
    if !state.config.read().await.dispatch.enabled() {
        return Err(disabled_404());
    }
    gate(state, headers, identity).await
}

fn operator_actor(identity: &Identity) -> Actor {
    Actor {
        kind: FromKind::Operator,
        id: identity.user.clone(),
        harness: String::new(),
        strength: Strength::Operator,
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn read_failed(e: impl std::fmt::Display) -> Response<Body> {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "dispatch-read-failed",
        e.to_string(),
    )
}

async fn read_rows(state: &Arc<KbHandles>) -> Result<Vec<Row>, Response<Body>> {
    let st = state.clone();
    match tokio::task::spawn_blocking(move || st.dispatch_ledger().and_then(|l| l.read_rows()))
        .await
    {
        Ok(Ok(rows)) => Ok(rows),
        Ok(Err(e)) => Err(read_failed(e)),
        Err(e) => Err(read_failed(e)),
    }
}

/// Append `news` in order under the ledger's own lock (inside
/// `spawn_blocking`), then fire `dispatch.updated` ONCE per appended row.
/// Returns the appended rows and the ledger afterwards. On a write failure
/// the rows already appended still get their event, then the error is
/// returned.
async fn append_and_emit(
    state: &Arc<KbHandles>,
    news: Vec<NewRow<'static>>,
) -> Result<(Vec<Row>, Vec<Row>), Response<Body>> {
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let ledger = st.dispatch_ledger()?;
        let mut appended = Vec::new();
        let mut failure = None;
        for n in news {
            match ledger.append(n) {
                Ok(r) => appended.push(r),
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        let rows = ledger.read_rows()?;
        Ok::<_, kb_core::Error>((appended, rows, failure))
    })
    .await;
    let (appended, rows, failure) = match res {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => {
            return Err(problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "dispatch-write-failed",
                e.to_string(),
            ))
        }
        Err(e) => {
            return Err(problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "dispatch-write-failed",
                e.to_string(),
            ))
        }
    };
    for row in &appended {
        dispatch_api::emit_updated(&state.bus, row, &rows);
    }
    match failure {
        None => Ok((appended, rows)),
        Some(kb_core::Error::BadRequest(m)) => {
            Err(problem(StatusCode::BAD_REQUEST, "dispatch-bad-request", m))
        }
        Some(e) => Err(problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "dispatch-write-failed",
            e.to_string(),
        )),
    }
}

/// `d-<n>`.
fn valid_id(s: &str) -> bool {
    s.strip_prefix("d-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A plain-token session id: ASCII alphanumerics plus `-`, `_`, `.`.
fn valid_session_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= SESSION_ID_MAX
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// The derived state of act `id`, or the 404 `dispatch-unknown` for an
/// absent id, a malformed id or a row that is not an act.
#[allow(clippy::result_large_err)]
fn state_of(rows: &[Row], id: &str) -> Result<String, Response<Body>> {
    let unknown = || {
        problem(
            StatusCode::NOT_FOUND,
            "dispatch-unknown",
            format!("no dispatch act {id:?}"),
        )
    };
    if !valid_id(id) {
        return Err(unknown());
    }
    build_show(rows, id, true)
        .map(|w| w.act.state)
        .ok_or_else(unknown)
}

fn operator_row(kind: Kind, identity: &Identity) -> NewRow<'static> {
    let mut n = NewRow::new(now(), kind, operator_actor(identity));
    // The operator's own rows are never waiting on anyone.
    n.consent = Consent::Free;
    n
}

// ---------------------------------------------------------------------------
// approve / deny
// ---------------------------------------------------------------------------

/// `POST /api/dispatch/{id}/approve` -- the ONLY writer of an approve row.
/// Only a `pending-operator` act can be approved.
pub async fn approve(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let st = match state_of(&rows, &id) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if st != "pending-operator" {
        return problem(
            StatusCode::CONFLICT,
            "dispatch-not-pending",
            format!("{id} is {st}, only a pending-operator act can be approved"),
        );
    }
    let mut n = operator_row(Kind::Approve, &identity);
    n.of = Some(id.clone());
    finish_one(&state, n, &id).await
}

/// `POST /api/dispatch/{id}/deny` -- a `pending-operator` or `queued` act.
pub async fn deny(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let st = match state_of(&rows, &id) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if st != "pending-operator" && st != "queued" {
        return problem(
            StatusCode::CONFLICT,
            "dispatch-not-pending",
            format!("{id} is {st}, only a pending-operator or queued act can be denied"),
        );
    }
    let mut n = operator_row(Kind::Deny, &identity);
    n.of = Some(id.clone());
    finish_one(&state, n, &id).await
}

/// Append one row that acts on `id`, answer with the new derived state.
async fn finish_one(state: &Arc<KbHandles>, n: NewRow<'static>, id: &str) -> Response<Body> {
    match append_and_emit(state, vec![n]).await {
        Ok((appended, rows)) => ok(OpsWire {
            ids: appended.iter().map(|r| r.id.clone()).collect(),
            state: state_of(&rows, id).ok(),
        }),
        Err(e) => e,
    }
}

// ---------------------------------------------------------------------------
// pause / resume / hands-off
// ---------------------------------------------------------------------------

fn policy_row(identity: &Identity, reason: &str, session: Option<&str>) -> NewRow<'static> {
    let mut n = operator_row(Kind::Policy, identity);
    n.reason = Some(reason.to_string());
    if let Some(s) = session {
        n.to = Some(Target {
            session_id: Some(s.to_string()),
            term_id: None,
            harness: String::new(),
            cwd_basename: String::new(),
        });
    }
    n
}

async fn set_paused(
    state: Arc<KbHandles>,
    identity: Identity,
    headers: HeaderMap,
    pause: bool,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let word = if pause { "paused" } else { "running" };
    // Already in the wanted state: a no-op with no row and no event.
    if crate::dispatch_delivery::PolicyView::from_rows(&rows).paused() == pause {
        return ok(OpsWire {
            ids: Vec::new(),
            state: Some(word.into()),
        });
    }
    let n = policy_row(&identity, if pause { "pause" } else { "unpause" }, None);
    match append_and_emit(&state, vec![n]).await {
        Ok((appended, _)) => ok(OpsWire {
            ids: appended.iter().map(|r| r.id.clone()).collect(),
            state: Some(word.into()),
        }),
        Err(e) => e,
    }
}

/// `POST /api/dispatch/pause` -- stop delivering anything, everywhere.
pub async fn pause(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    set_paused(state, identity, headers, true).await
}

/// `POST /api/dispatch/resume` -- lift the global pause.
pub async fn resume(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    set_paused(state, identity, headers, false).await
}

/// `POST /api/dispatch/hands-off` -- `{session_id, on}`. The body is parsed
/// AFTER the gate (an extractor would answer before it).
pub async fn hands_off(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    let bad = |detail: &str| problem(StatusCode::BAD_REQUEST, "dispatch-bad-request", detail);
    if body.len() > BODY_MAX {
        return bad("request body over 4 KiB");
    }
    let req: HandsOffReq = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => return bad("body must be {\"session_id\": string, \"on\": bool}"),
    };
    if !valid_session_token(&req.session_id) {
        return bad("session_id must be a plain token (letters, digits, - _ .)");
    }
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let word = if req.on { "hands-off" } else { "hands-on" };
    if crate::dispatch_delivery::PolicyView::from_rows(&rows).is_hands_off(&req.session_id)
        == req.on
    {
        return ok(OpsWire {
            ids: Vec::new(),
            state: Some(word.into()),
        });
    }
    let n = policy_row(&identity, word, Some(&req.session_id));
    match append_and_emit(&state, vec![n]).await {
        Ok((appended, _)) => ok(OpsWire {
            ids: appended.iter().map(|r| r.id.clone()).collect(),
            state: Some(word.into()),
        }),
        Err(e) => e,
    }
}

/// `GET /api/dispatch/policy` -- the global pause flag and the hands-off
/// sessions, folded with the SAME `PolicyView` the delivery service reads.
pub async fn policy(State(state): State<Arc<KbHandles>>) -> Response<Body> {
    if !state.config.read().await.dispatch.enabled() {
        return disabled_404();
    }
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let mut resp = (StatusCode::OK, Json(policy_wire(&rows))).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// Fold the ledger into the policy wire. PURE.
pub(crate) fn policy_wire(rows: &[Row]) -> PolicyWire {
    let view = crate::dispatch_delivery::PolicyView::from_rows(rows);
    let mut hands_off: Vec<String> = rows
        .iter()
        .filter(|r| r.kind == Kind::Policy)
        .filter_map(|r| r.to.as_ref().and_then(|t| t.session_id.clone()))
        .filter(|s| view.is_hands_off(s))
        .collect();
    hands_off.sort();
    hands_off.dedup();
    PolicyWire {
        paused: view.paused(),
        hands_off,
    }
}

// ---------------------------------------------------------------------------
// stop-chain
// ---------------------------------------------------------------------------

/// The acts a chain stop cancels: every act in `root`'s thread (the root
/// included) whose derived state is `pending-operator` or `queued`, deepest
/// first (then newest first). `None` when `root` is not an act. PURE.
///
/// A delivered act is not on the list: the ledger can only cancel what has
/// not been delivered.
pub(crate) fn stop_targets(rows: &[Row], root: &str) -> Option<Vec<(String, Option<Target>)>> {
    build_show(rows, root, true)?;
    let mut found: Vec<(u8, u64, String, Option<Target>)> = Vec::new();
    let mut cursor = None;
    loop {
        let page = build_list(
            rows,
            &Filters {
                root: Some(root.to_string()),
                limit: LIST_MAX,
                cursor,
                ..Filters::default()
            },
            true,
        );
        for it in &page.items {
            let a = &it.act;
            let deliverable = matches!(
                a.kind,
                Kind::Start | Kind::Send | Kind::Answer | Kind::Ask | Kind::Resume | Kind::Reply
            );
            if deliverable && (a.state == "pending-operator" || a.state == "queued") {
                found.push((a.depth.min(MAX_DEPTH), a.seq, a.id.clone(), a.to.clone()));
            }
        }
        match page.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    found.sort_by_key(|(depth, seq, _, _)| (std::cmp::Reverse(*depth), std::cmp::Reverse(*seq)));
    Some(found.into_iter().map(|(_, _, id, to)| (id, to)).collect())
}

/// `POST /api/dispatch/{root}/stop-chain` -- one `stop` row per undelivered,
/// non-terminal act in the thread, deepest first. An empty chain is a 200
/// no-op (no row, no event).
pub async fn stop_chain(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(root): Path<String>,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    if let Err(e) = state_of(&rows, &root) {
        return e;
    }
    // A mid-chain id names no thread: refuse rather than a silent no-op.
    if build_show(&rows, &root, true).is_some_and(|w| w.act.root != root) {
        return problem(
            StatusCode::BAD_REQUEST,
            "dispatch-bad-request",
            format!("{root:?} is not a thread root"),
        );
    }
    let targets = stop_targets(&rows, &root).unwrap_or_default();
    let news: Vec<NewRow<'static>> = targets
        .into_iter()
        .map(|(id, to)| {
            let mut n = operator_row(Kind::Stop, &identity);
            n.of = Some(id);
            n.to = to;
            n.root = Some(root.clone());
            n.reason = Some("stop-chain".into());
            n
        })
        .collect();
    if news.is_empty() {
        return ok(OpsWire {
            ids: Vec::new(),
            state: None,
        });
    }
    match append_and_emit(&state, news).await {
        Ok((appended, _)) => ok(OpsWire {
            ids: appended.iter().map(|r| r.id.clone()).collect(),
            state: None,
        }),
        Err(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tokens_are_plain() {
        assert!(valid_session_token("s-aa11"));
        assert!(valid_session_token("0b1c2d3e-4f50-6789-abcd-ef0123456789"));
        assert!(valid_session_token("a.b_c-d"));
        assert!(!valid_session_token(""));
        assert!(!valid_session_token("has space"));
        assert!(!valid_session_token("a/b"));
        assert!(!valid_session_token("a;b"));
        assert!(!valid_session_token("é"));
        assert!(!valid_session_token(&"a".repeat(SESSION_ID_MAX + 1)));
        assert!(valid_session_token(&"a".repeat(SESSION_ID_MAX)));
    }

    #[test]
    fn ids_must_look_like_d_n() {
        assert!(valid_id("d-1"));
        assert!(valid_id("d-120"));
        assert!(!valid_id("d-"));
        assert!(!valid_id("d-x"));
        assert!(!valid_id("1"));
        assert!(!valid_id("../d-1"));
    }

    /// The approve-only-via-gate pin. The ledger cannot tell an operator
    /// approve from any other (a row is a row), so the ROUTE layer is the
    /// guard: `Kind::Approve` is written ONLY in this module. Every other
    /// source file in this crate that names it is a READ (a derivation or a
    /// word table), listed here with the reason. A new file naming it fails
    /// this test until a human decides which kind it is.
    #[test]
    fn only_this_module_writes_an_approve_row() {
        const READ_SIDE: [(&str, &str); 1] = [(
            "routes/dispatch_api.rs",
            "word table + thread/state rendering of approve rows (a read route)",
        )];
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for ent in std::fs::read_dir(dir).unwrap().flatten() {
                let p = ent.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|e| e == "rs") {
                    out.push(p);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&src, &mut files);
        let mut naming = Vec::new();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            // Non-test code only: everything before the first `#[cfg(test)]`.
            let code = text.split("#[cfg(test)]").next().unwrap_or("");
            // Build the needle at runtime so this test does not name itself.
            let needle = format!("Kind::{}", "Approve");
            if code.contains(&needle) {
                let rel = f
                    .strip_prefix(&src)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                naming.push(rel);
            }
        }
        naming.sort();
        let mut expected: Vec<String> = READ_SIDE.iter().map(|(p, _)| p.to_string()).collect();
        expected.push("routes/dispatch_ops.rs".into());
        expected.sort();
        assert_eq!(
            naming, expected,
            "Kind::Approve must appear in non-test code only in the operator ops module \
             (writer) and the listed read-side files"
        );
    }
}
