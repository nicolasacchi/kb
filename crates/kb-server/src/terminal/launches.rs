//! Saved launches: ONE daemon-owned list (`kb-term-launches/1`) of the
//! terminals the operator starts often, the same on every device.
//!
//! The daemon only STORES the list. Starting one is the SPA's job through the
//! existing `POST /api/terms`, with every check of that route; this module
//! never talks to the runner. A saved folder may be gone by then: the entry
//! stays, and the launch says so.
//!
//! Routes (`/api/term-launches[/{id}]`, beside `/api/term-prompts` and like it
//! outside `/api/terms/...`) are terminal-tier routes: every handler runs
//! [`gate`] (mutations) or [`gate_read`] (GET) first, so token callers are
//! refused and loopback does not bypass. The store follows [`super::prompts`]
//! (whose HTTP and file helpers it uses): one daemon-wide async lock held
//! across the load-modify-write and the emit, the file IO on the blocking
//! pool, tmp file -> fsync -> rename, the whole mutation in one detached task.
//!
//! The document is `{"schema":"kb-term-launches/1","rev","items":[…]}`. The
//! `Vec` order is the order; `rev` bumps by 1 per durable mutation and is the
//! ETag. There is one file and no cap on files, so an emptied list keeps its
//! file and its `rev` never goes back. An unknown schema or corrupt JSON is
//! refused with a typed 500 and the file is left untouched.
//!
//! Names, folders and first prompts are operator-authored content: never
//! logged, never indexed, never in an event or a problem `detail`; the `Debug`
//! impls of the types that carry them elide them.

use std::fmt;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::paths::KbPaths;
use serde::{Deserialize, Serialize};

use super::prompts::{
    bad_request, is_minted_id, mint_id, no_store, parse_body, parse_if_match, problem,
    stale_problem, validate_text, with_etag, write_private, IfMatch, StoreError as PromptError,
    ERR_PRECONDITION_REQUIRED,
};
use super::wire::Renderer;
use crate::middleware::Identity;
use crate::routes::terms::{free_text, parse_harness};
use crate::state::KbHandles;
use crate::terminal::gate::{gate, gate_read};

/// The on-disk schema string.
pub const SCHEMA: &str = "kb-term-launches/1";
/// Longest name, in characters after trimming.
pub const MAX_NAME_CHARS: usize = 60;
/// Most saved launches.
pub const MAX_ITEMS: usize = 50;
/// The prefix of a minted id (`l_` plus 12 lowercase hex).
const ID_PREFIX: &str = "l_";

/// `urn:kb:errors:bad-launch` — a field of the saved launch is not valid (400).
pub(crate) const ERR_BAD_LAUNCH: &str = "urn:kb:errors:bad-launch";
/// `urn:kb:errors:launches-full` — the list already holds `MAX_ITEMS` (409).
pub(crate) const ERR_LAUNCHES_FULL: &str = "urn:kb:errors:launches-full";
/// `urn:kb:errors:launch-not-found` — no such saved launch (404).
pub(crate) const ERR_LAUNCH_NOT_FOUND: &str = "urn:kb:errors:launch-not-found";
/// `urn:kb:errors:launches-stale` — `If-Match` named an old revision (412).
pub(crate) const ERR_LAUNCHES_STALE: &str = "urn:kb:errors:launches-stale";
/// `urn:kb:errors:launches-corrupt` — the file is unreadable or has an
/// unknown schema; it is left untouched (500).
pub(crate) const ERR_LAUNCHES_CORRUPT: &str = "urn:kb:errors:launches-corrupt";
/// `urn:kb:errors:launches-io` — the file could not be read or written (500).
pub(crate) const ERR_LAUNCHES_IO: &str = "urn:kb:errors:launches-io";

// ---------------------------------------------------------------------------
// Wire + stored types
// ---------------------------------------------------------------------------

// One saved launch, on the wire and in the file. `renderer` is only ever
// "fullscreen" (classic is the absent value), as in the launch body.
// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermLaunch {
    pub id: String,
    pub name: String,
    pub harness: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub renderer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub prompt: Option<String>,
}

impl fmt::Debug for TermLaunch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermLaunch")
            .field("id", &self.id)
            .field("harness", &self.harness)
            .finish_non_exhaustive()
    }
}

// The whole list.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermLaunchList {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    pub items: Vec<TermLaunch>,
}

// `POST` body.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermLaunchAdd {
    pub name: String,
    pub harness: String,
    pub cwd: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub renderer: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub prompt: Option<String>,
}

// `PATCH` body: at least one field. An absent field is left as it is;
// `renderer` "classic" and an empty `prompt` clear theirs.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermLaunchPatch {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub harness: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cwd: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub renderer: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub prompt: Option<String>,
}

// The `term.launches` SSE payload: the new revision, never any text. A client
// refetches the list.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermLaunchesEvent {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
}

// ---------------------------------------------------------------------------
// The store (sync; the handlers hold the daemon-wide lock around it)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
struct Doc {
    schema: String,
    rev: u64,
    items: Vec<TermLaunch>,
}

impl Doc {
    fn into_list(self) -> TermLaunchList {
        TermLaunchList {
            rev: self.rev,
            items: self.items,
        }
    }
}

/// Why a store operation refused. Carries no text of the saved launch.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StoreError {
    BadLaunch(&'static str),
    Full,
    NotFound,
    Stale { current: u64 },
    Corrupt,
    Io,
}

/// One mutation.
pub(crate) enum Op {
    Add(TermLaunchAdd),
    Patch { id: String, patch: TermLaunchPatch },
    Delete { id: String },
}

/// What [`apply`] did. `changed` is false for a no-op PATCH (no rev bump,
/// no file write, no event).
#[derive(Debug)]
pub(crate) struct Applied {
    pub list: TermLaunchList,
    pub changed: bool,
}

/// The item as it is stored, or why it may not be. The harness, the folder and
/// the renderer follow the rules of the launch route; the first prompt has the
/// bounds of a queued prompt and is one line, because a line break in a paste
/// is an Enter.
fn check(raw: TermLaunch) -> Result<TermLaunch, StoreError> {
    let name = raw.name.trim();
    if name.is_empty() {
        return Err(StoreError::BadLaunch("the name must not be empty"));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(StoreError::BadLaunch("the name is over 60 characters"));
    }
    if name.chars().any(char::is_control) {
        return Err(StoreError::BadLaunch(
            "the name must not contain control characters",
        ));
    }
    let Some(harness) = parse_harness(&raw.harness) else {
        return Err(StoreError::BadLaunch("unknown harness"));
    };
    if !free_text(&raw.cwd) || !std::path::Path::new(&raw.cwd).is_absolute() {
        return Err(StoreError::BadLaunch("cwd must be an absolute path"));
    }
    let renderer = match raw.renderer.as_deref() {
        None => None,
        Some(r) => match Renderer::parse(r) {
            None => return Err(StoreError::BadLaunch("unknown renderer")),
            Some(Renderer::Classic) => None,
            Some(Renderer::Fullscreen) if !Renderer::has_fullscreen(harness) => {
                return Err(StoreError::BadLaunch("renderer needs claude or omp"))
            }
            Some(r @ Renderer::Fullscreen) => Some(r.as_str().to_string()),
        },
    };
    let prompt = match raw.prompt.as_deref() {
        None => None,
        Some(p) if p.trim().is_empty() => None,
        Some(p) => {
            let text = validate_text(p).map_err(|e| match e {
                PromptError::BadText(why) => StoreError::BadLaunch(why),
                _ => StoreError::Io,
            })?;
            if text.chars().any(|c| c.is_control() && c != '\t') {
                return Err(StoreError::BadLaunch(
                    "the first prompt must be one line without control characters",
                ));
            }
            Some(text)
        }
    };
    Ok(TermLaunch {
        name: name.to_string(),
        renderer,
        prompt,
        ..raw
    })
}

fn load_doc(paths: &KbPaths) -> Result<Doc, StoreError> {
    let bytes = match std::fs::read(paths.term_launches_file()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Doc {
                schema: SCHEMA.to_string(),
                rev: 0,
                items: Vec::new(),
            })
        }
        Err(_) => {
            tracing::warn!("term-launches: file unreadable");
            return Err(StoreError::Io);
        }
    };
    // The serde error is dropped on purpose: it must not become a log line
    // or a response detail.
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc) if doc.schema == SCHEMA => Ok(doc),
        _ => {
            tracing::warn!(
                "term-launches: file refused (corrupt or unknown schema), left untouched"
            );
            Err(StoreError::Corrupt)
        }
    }
}

fn save_doc(paths: &KbPaths, doc: &Doc) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(doc).map_err(|_| StoreError::Io)?;
    write_private(&paths.term_launches_file(), &bytes).map_err(|_| {
        tracing::warn!("term-launches: file write failed");
        StoreError::Io
    })
}

/// Read the list (rev 0 and no items when there is no file).
pub(crate) fn read_list(paths: &KbPaths) -> Result<TermLaunchList, StoreError> {
    Ok(load_doc(paths)?.into_list())
}

/// Apply one mutation. The CALLER holds the daemon-wide lock. `if_match` is
/// the revision the client saw (`None` = unconditional: only an add and an
/// unconditional delete pass `None`).
pub(crate) fn apply(paths: &KbPaths, if_match: Option<u64>, op: Op) -> Result<Applied, StoreError> {
    let mut doc = load_doc(paths)?;
    if let Some(seen) = if_match {
        if seen != doc.rev {
            return Err(StoreError::Stale { current: doc.rev });
        }
    }
    let position = |doc: &Doc, id: &str| {
        doc.items
            .iter()
            .position(|i| i.id == id)
            .ok_or(StoreError::NotFound)
    };
    let changed = match op {
        Op::Add(add) => {
            let item = check(TermLaunch {
                id: mint_id(ID_PREFIX).map_err(|_| StoreError::Io)?,
                name: add.name,
                harness: add.harness,
                cwd: add.cwd,
                renderer: add.renderer,
                prompt: add.prompt,
            })?;
            if doc.items.len() >= MAX_ITEMS {
                return Err(StoreError::Full);
            }
            doc.items.push(item);
            true
        }
        Op::Patch { id, patch } => {
            let idx = position(&doc, &id)?;
            let old = doc.items[idx].clone();
            let next = check(TermLaunch {
                id,
                name: patch.name.unwrap_or_else(|| old.name.clone()),
                harness: patch.harness.unwrap_or_else(|| old.harness.clone()),
                cwd: patch.cwd.unwrap_or_else(|| old.cwd.clone()),
                renderer: patch.renderer.or_else(|| old.renderer.clone()),
                prompt: patch.prompt.or_else(|| old.prompt.clone()),
            })?;
            let changed = next != old;
            doc.items[idx] = next;
            changed
        }
        Op::Delete { id } => {
            let idx = position(&doc, &id)?;
            doc.items.remove(idx);
            true
        }
    };
    if changed {
        doc.rev += 1;
        save_doc(paths, &doc)?;
        tracing::debug!(rev = doc.rev, "term-launches: list mutated");
    }
    Ok(Applied {
        list: doc.into_list(),
        changed,
    })
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn list_response(status: StatusCode, list: &TermLaunchList) -> Response<Body> {
    match serde_json::to_vec(list) {
        Ok(bytes) => {
            let resp =
                (status, [(header::CONTENT_TYPE, "application/json")], bytes).into_response();
            with_etag(no_store(resp), list.rev)
        }
        Err(_) => store_error_response(StoreError::Io),
    }
}

fn store_error_response(e: StoreError) -> Response<Body> {
    match e {
        StoreError::BadLaunch(why) => {
            problem(ERR_BAD_LAUNCH, StatusCode::BAD_REQUEST, "Bad Request", why)
        }
        StoreError::Full => problem(
            ERR_LAUNCHES_FULL,
            StatusCode::CONFLICT,
            "Conflict",
            "there are already 50 saved launches; delete one first",
        ),
        StoreError::NotFound => problem(
            ERR_LAUNCH_NOT_FOUND,
            StatusCode::NOT_FOUND,
            "Not Found",
            "no such saved launch",
        ),
        StoreError::Stale { current } => with_etag(
            stale_problem(ERR_LAUNCHES_STALE, "the saved launches", current),
            current,
        ),
        StoreError::Corrupt => problem(
            ERR_LAUNCHES_CORRUPT,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "the saved launches are unreadable or have an unknown schema; the file was left untouched",
        ),
        StoreError::Io => problem(
            ERR_LAUNCHES_IO,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "the saved launches could not be read or written",
        ),
    }
}

#[allow(clippy::result_large_err)]
fn check_id(id: &str) -> Result<(), Response<Body>> {
    if is_minted_id(ID_PREFIX, id) {
        Ok(())
    } else {
        Err(bad_request("invalid saved launch id"))
    }
}

/// Emit `term.launches` `{rev}` for one durable mutation.
fn emit_changed(state: &KbHandles, rev: u64) {
    state.bus.emit(
        "term.launches",
        serde_json::to_value(TermLaunchesEvent { rev }).unwrap_or(serde_json::Value::Null),
    );
}

/// Run one mutation to completion in ONE detached task (see
/// [`super::prompts`]): a client that disconnects mid-request can never leave
/// the file written but the event unsent.
async fn mutate(
    state: &Arc<KbHandles>,
    if_match: Option<u64>,
    op: Op,
    ok_status: StatusCode,
) -> Response<Body> {
    let owner = Arc::clone(state);
    let paths = Arc::clone(&state.paths);
    let task = tokio::spawn(async move {
        let guard = owner.terminals.launches_lock.lock().await;
        let joined = tokio::task::spawn_blocking(move || apply(&paths, if_match, op)).await;
        let out = joined.unwrap_or(Err(StoreError::Io));
        if let Ok(applied) = &out {
            if applied.changed {
                emit_changed(&owner, applied.list.rev);
            }
        }
        drop(guard);
        out
    });
    match task.await.unwrap_or(Err(StoreError::Io)) {
        Ok(applied) => list_response(ok_status, &applied.list),
        Err(e) => store_error_response(e),
    }
}

/// `GET /api/term-launches` — the list, with its `ETag`.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    // A rename is atomic, so a reader never sees a torn file; no lock.
    let paths = Arc::clone(&state.paths);
    match tokio::task::spawn_blocking(move || read_list(&paths)).await {
        Ok(Ok(list)) => list_response(StatusCode::OK, &list),
        Ok(Err(e)) => store_error_response(e),
        Err(_) => store_error_response(StoreError::Io),
    }
}

/// `POST /api/term-launches` — append one (201). No `If-Match`: adds commute.
pub async fn add(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let parsed: TermLaunchAdd = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    mutate(&state, None, Op::Add(parsed), StatusCode::CREATED).await
}

/// `PATCH /api/term-launches/{id}` — change fields of one. `If-Match`
/// REQUIRED (428 without, 412 when stale).
pub async fn patch(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = check_id(&id) {
        return e;
    }
    let rev = match parse_if_match(&headers) {
        IfMatch::Rev(r) => r,
        IfMatch::Absent => {
            return problem(
                ERR_PRECONDITION_REQUIRED,
                StatusCode::PRECONDITION_REQUIRED,
                "Precondition Required",
                "PATCH requires an `If-Match` header carrying the list's ETag",
            )
        }
        IfMatch::Malformed => return bad_request("malformed If-Match header"),
    };
    let parsed: TermLaunchPatch = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    if parsed.name.is_none()
        && parsed.harness.is_none()
        && parsed.cwd.is_none()
        && parsed.renderer.is_none()
        && parsed.prompt.is_none()
    {
        return bad_request(
            "PATCH needs at least one of `name`, `harness`, `cwd`, `renderer`, `prompt`",
        );
    }
    mutate(
        &state,
        Some(rev),
        Op::Patch { id, patch: parsed },
        StatusCode::OK,
    )
    .await
}

/// `DELETE /api/term-launches/{id}` — remove one and answer the list. Honours
/// `If-Match` when present (412 when stale).
pub async fn delete(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = check_id(&id) {
        return e;
    }
    let rev = match parse_if_match(&headers) {
        IfMatch::Rev(r) => Some(r),
        IfMatch::Absent => None,
        IfMatch::Malformed => return bad_request("malformed If-Match header"),
    };
    mutate(&state, rev, Op::Delete { id }, StatusCode::OK).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;
    use tracing_subscriber::fmt::MakeWriter;

    const SENTINEL: &str = "synthetic-launch-sentinel-3c9f";

    fn fixture() -> (tempfile::TempDir, KbPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        (tmp, paths)
    }

    fn body(name: &str) -> TermLaunchAdd {
        TermLaunchAdd {
            name: name.to_string(),
            harness: "claude".to_string(),
            cwd: "/srv/demo".to_string(),
            renderer: None,
            prompt: None,
        }
    }

    fn add(paths: &KbPaths, b: TermLaunchAdd) -> Result<Applied, StoreError> {
        apply(paths, None, Op::Add(b))
    }

    fn edit(
        paths: &KbPaths,
        rev: u64,
        id: &str,
        patch: TermLaunchPatch,
    ) -> Result<Applied, StoreError> {
        apply(
            paths,
            Some(rev),
            Op::Patch {
                id: id.to_string(),
                patch,
            },
        )
    }

    fn refused(paths: &KbPaths, b: TermLaunchAdd) -> bool {
        matches!(add(paths, b), Err(StoreError::BadLaunch(_)))
    }

    #[test]
    fn roundtrip_keeps_the_order_and_omits_what_is_not_set() {
        let (_t, paths) = fixture();
        assert_eq!(read_list(&paths).unwrap().rev, 0);
        assert!(
            !paths.term_launches_file().exists(),
            "a read creates nothing"
        );
        add(&paths, body("  first  ")).unwrap();
        let l = add(
            &paths,
            TermLaunchAdd {
                renderer: Some("fullscreen".into()),
                prompt: Some("  run the tests  ".into()),
                ..body("second")
            },
        )
        .unwrap()
        .list;
        assert_eq!(l.rev, 2);
        assert_eq!(l.items[0].name, "first", "a name is stored trimmed");
        assert_eq!(l.items[1].prompt.as_deref(), Some("run the tests"));
        assert_eq!(l.items[1].renderer.as_deref(), Some("fullscreen"));
        assert!(is_minted_id("l_", &l.items[0].id), "{}", l.items[0].id);
        assert_ne!(l.items[0].id, l.items[1].id);
        let again = read_list(&paths).unwrap();
        assert_eq!(again.items, l.items);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(paths.term_launches_file()).unwrap()).unwrap();
        assert_eq!(raw["schema"], SCHEMA);
        assert_eq!(raw["rev"], 2);
        assert!(raw["items"][0].get("renderer").is_none());
        assert!(raw["items"][0].get("prompt").is_none());
    }

    #[test]
    fn field_rules_are_those_of_the_launch_route_and_of_the_prompt_queue() {
        let (_t, paths) = fixture();
        assert!(refused(&paths, body(" ")));
        assert!(refused(&paths, body(&"n".repeat(61))));
        assert!(refused(&paths, body("a\nb")));
        assert!(add(&paths, body(&"é".repeat(60))).is_ok(), "60 characters");
        for harness in ["", "bash", "Claude"] {
            assert!(refused(
                &paths,
                TermLaunchAdd {
                    harness: harness.into(),
                    ..body("x")
                }
            ));
        }
        for cwd in ["", "relative", "/a\u{0}b", "/a\nb"] {
            assert!(refused(
                &paths,
                TermLaunchAdd {
                    cwd: cwd.into(),
                    ..body("x")
                }
            ));
        }
        let renderer = |harness: &str, r: &str| {
            add(
                &paths,
                TermLaunchAdd {
                    harness: harness.into(),
                    renderer: Some(r.into()),
                    ..body("x")
                },
            )
        };
        assert!(renderer("claude", "huge").is_err());
        assert!(renderer("codex", "fullscreen").is_err());
        for harness in ["claude", "omp"] {
            let l = renderer(harness, "fullscreen").unwrap().list;
            assert_eq!(
                l.items.last().unwrap().renderer.as_deref(),
                Some("fullscreen"),
                "{harness}"
            );
        }
        let l = renderer("codex", "classic").unwrap().list;
        assert_eq!(l.items.last().unwrap().renderer, None, "classic is absent");
        let prompt = |p: String| {
            add(
                &paths,
                TermLaunchAdd {
                    prompt: Some(p),
                    ..body("x")
                },
            )
        };
        assert!(prompt("a\nb".into()).is_err(), "a line break is an Enter");
        assert!(prompt("a\0b".into()).is_err());
        assert!(prompt("a".repeat(8193)).is_err());
        assert!(prompt("a".repeat(8192)).is_ok());
        let l = prompt(" \n ".into()).unwrap().list;
        assert_eq!(l.items.last().unwrap().prompt, None, "blank is none");
    }

    #[test]
    fn the_fiftieth_is_accepted_and_the_next_is_not() {
        let (_t, paths) = fixture();
        for i in 0..MAX_ITEMS {
            add(&paths, body(&format!("p{i}"))).unwrap();
        }
        assert_eq!(add(&paths, body("over")).unwrap_err(), StoreError::Full);
        let l = read_list(&paths).unwrap();
        assert_eq!((l.items.len(), l.rev), (50, 50));
        let id = l.items[0].id.clone();
        apply(&paths, None, Op::Delete { id }).unwrap();
        assert!(add(&paths, body("room")).is_ok());
    }

    #[test]
    fn a_patch_changes_only_its_fields_and_can_clear_two() {
        let (_t, paths) = fixture();
        let l = add(
            &paths,
            TermLaunchAdd {
                renderer: Some("fullscreen".into()),
                prompt: Some("go".into()),
                ..body("old")
            },
        )
        .unwrap()
        .list;
        let id = l.items[0].id.clone();
        let renamed = edit(
            &paths,
            1,
            &id,
            TermLaunchPatch {
                name: Some("new".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .list;
        assert_eq!(renamed.rev, 2);
        assert_eq!(
            renamed.items[0],
            TermLaunch {
                name: "new".into(),
                ..l.items[0].clone()
            }
        );
        // Codex has no full screen: a change to it needs that cleared with it.
        let codex = |renderer: Option<&str>| TermLaunchPatch {
            harness: Some("codex".into()),
            renderer: renderer.map(String::from),
            prompt: Some(String::new()),
            ..Default::default()
        };
        assert!(matches!(
            edit(&paths, 2, &id, codex(None)),
            Err(StoreError::BadLaunch(_))
        ));
        let l = edit(&paths, 2, &id, codex(Some("classic"))).unwrap().list;
        assert_eq!(l.items[0].renderer, None);
        assert_eq!(l.items[0].prompt, None);
        // The same again changes nothing.
        let r = edit(&paths, 3, &id, codex(Some("classic"))).unwrap();
        assert!(!r.changed);
        assert_eq!(r.list.rev, 3);
        assert_eq!(
            edit(&paths, 3, "l_000000000000", codex(None)).unwrap_err(),
            StoreError::NotFound
        );
    }

    #[test]
    fn a_stale_write_is_refused_and_the_file_is_byte_identical() {
        let (_t, paths) = fixture();
        let id = add(&paths, body("a")).unwrap().list.items[0].id.clone();
        let before = std::fs::read(paths.term_launches_file()).unwrap();
        let rename = TermLaunchPatch {
            name: Some("b".into()),
            ..Default::default()
        };
        assert_eq!(
            edit(&paths, 0, &id, rename).unwrap_err(),
            StoreError::Stale { current: 1 }
        );
        assert_eq!(
            apply(&paths, Some(0), Op::Delete { id }).unwrap_err(),
            StoreError::Stale { current: 1 }
        );
        assert_eq!(std::fs::read(paths.term_launches_file()).unwrap(), before);
    }

    #[test]
    fn an_emptied_list_keeps_its_revision() {
        let (_t, paths) = fixture();
        let id = add(&paths, body("a")).unwrap().list.items[0].id.clone();
        let l = apply(&paths, Some(1), Op::Delete { id }).unwrap().list;
        assert!(l.items.is_empty());
        assert_eq!(l.rev, 2);
        assert_eq!(read_list(&paths).unwrap().rev, 2);
    }

    #[test]
    fn unknown_schema_and_corrupt_json_are_refused_and_left_untouched() {
        let (_t, paths) = fixture();
        let file = paths.term_launches_file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        for bytes in [
            &b"{\"schema\":\"kb-term-launches/9\",\"rev\":3,\"items\":[]}"[..],
            &b"{not json"[..],
        ] {
            std::fs::write(&file, bytes).unwrap();
            assert_eq!(read_list(&paths).unwrap_err(), StoreError::Corrupt);
            assert_eq!(add(&paths, body("x")).unwrap_err(), StoreError::Corrupt);
            assert_eq!(std::fs::read(&file).unwrap(), bytes);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_the_owners_alone_and_leaves_no_tmp_file() {
        use std::os::unix::fs::PermissionsExt;
        let (_t, paths) = fixture();
        add(&paths, body("a")).unwrap();
        let file = paths.term_launches_file();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let stray = std::fs::read_dir(file.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(stray, 0);
    }

    #[derive(Clone)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Write for Capture {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Capture {
        type Writer = Capture;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    #[test]
    fn neither_the_log_nor_debug_output_contains_the_text() {
        let cap = Capture(Arc::new(Mutex::new(Vec::new())));
        let sub = tracing_subscriber::fmt()
            .with_writer(cap.clone())
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(sub, || {
            let (_t, paths) = fixture();
            let secret = || TermLaunchAdd {
                name: SENTINEL.into(),
                cwd: format!("/srv/{SENTINEL}"),
                prompt: Some(SENTINEL.into()),
                ..body("x")
            };
            let applied = add(&paths, secret()).unwrap();
            assert!(!format!("{applied:?}").contains(SENTINEL));
            let _ = apply(
                &paths,
                Some(9),
                Op::Delete {
                    id: "l_000000000000".into(),
                },
            );
            // A corrupt file logs too: it must not echo its content.
            std::fs::write(
                paths.term_launches_file(),
                format!("{{\"schema\":\"{SENTINEL}\"}}"),
            )
            .unwrap();
            let _ = add(&paths, secret());
        });
        let logged = String::from_utf8_lossy(&cap.0.lock().unwrap()).into_owned();
        assert!(
            logged.contains("term-launches"),
            "the module logs: {logged}"
        );
        assert!(!logged.contains(SENTINEL), "text reached the log: {logged}");
    }

    #[test]
    fn event_payload_keys_match_the_declared_schema_keys() {
        let v = serde_json::to_value(TermLaunchesEvent { rev: 3 }).unwrap();
        let got: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(got, crate::routes::schema::TERM_LAUNCHES_KEYS);
    }
}
