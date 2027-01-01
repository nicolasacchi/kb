//! `GET /api/terms/{id}/ls?path=&root=` and `GET /api/terms/{id}/file?path=&root=`
//! (FXLS): list and download files from a terminal's working area.
//!
//! The runner owns the files (kb-server runs in a container that cannot
//! see the host's working directories) and enforces containment in the
//! kernel (`openat2`, see `kb-term`'s `runner::files`). This module only
//! relays: it validates the request shape, asks the runner, and shapes the
//! HTTP answer. It reads no file itself and holds no path it was not handed
//! by the runner.
//!
//! **The gate is the shared GET gate** (`gate::gate_read`), the FIRST
//! statement of both handlers: tier enabled (else a bodiless 404), the
//! `X-Kb-Intent: terminal` header, an exact-if-present `Origin`,
//! `Sec-Fetch-Site` of `same-origin`/`none` when present, no token callers,
//! and no loopback bypass. A refused request never dials the runner.
//!
//! **A download is never rendered.** The answer is always
//! `Content-Type: application/octet-stream`, `Content-Disposition:
//! attachment` with a sanitised file name, `X-Content-Type-Options:
//! nosniff` and `Cache-Control: no-store`, whatever the file is or is
//! called: a downloaded `.html` cannot run on the kb origin, and no type is
//! sniffed or taken from the sender. Raw bytes cannot be scrubbed, so the
//! route lives strictly inside the terminal tier and persists nothing.
//!
//! **Streamed, never buffered whole.** The body is pulled from the runner
//! one chunk of at most [`CHUNK_MAX_BYTES`] at a time (`fs_get` with a
//! running offset), the next pull starting only when the previous chunk was
//! written, so peak memory is one chunk however large the file. The
//! per-file cap is [`FILE_MAX_BYTES`] (32 MiB, the same constant as the
//! upload door): a larger file is `413` before any byte. If a later chunk
//! fails, or the file's size or mtime changed since the first chunk, the
//! stream ends with an error, so the client sees a body shorter than the
//! `Content-Length` it was promised rather than a spliced file.
//!
//! The browser cannot send the intent header on a plain `<a download>`
//! navigation, so the SPA fetches with the header, takes a blob and saves
//! it through an object-URL anchor; `ls` is the same fetch returning JSON.
//! **Kept originals (FXSAVE).** `GET /api/terms/{id}/kept/{artifact_id}`
//! hands the operator back the verbatim bytes of a file kept in the files
//! corpus. It takes the SAME `gate_read` gate and the SAME
//! [`download_response`] shape as `/file`: always octet-stream,
//! attachment, nosniff, no-store, never the stored or sender-chosen mime.
//! The blob path is derived ONLY from the artifact id (see [`kept_blob`]);
//! every failure is one identical 404.
//!
//! **Extra browse roots (BROWSEROOT).** `root` is `cwd`, `up` or
//! `browse:<n>`, an index into `[terminal.files] browse_roots` (empty by
//! default, so nothing changes until the operator lists a root). The
//! relay checks the index against the live config BEFORE dialling the
//! runner (a missing index is a 404 `unknown-root`) and sends the
//! validated list with the request, and only with a `browse:<n>` request,
//! so a runner too old to know the field still serves `cwd` and `up`; when
//! such a runner answers a browse request `bad-request` the relay answers
//! 501 `runner-too-old`. The browser sees roots as an index and a
//! basename label only, never an absolute path.
//!
//! Nothing here emits an SSE event.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use serde::Deserialize;

use crate::middleware::Identity;
use crate::routes::terms::{
    bad_request, no_store, payload_too_large, runner_bad_reply, runner_down, runner_err, runner_for,
};
use crate::state::KbHandles;
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::gate::gate_read;
use crate::terminal::runner_client::{FsGetReply, RunnerError, UnixRunner};
use crate::terminal::upload::{CHUNK_MAX_BYTES, FILE_MAX_BYTES};
use crate::terminal::wire::{
    BrowseRootLabel, RunnerReply, RunnerRequest, TermLsAnswer, TermRecentAnswer,
};

/// `urn:kb:errors:terminal-not-a-file` — the path names something that is
/// not a regular file (or, for a listing, not a directory): a symlink,
/// fifo, socket or device.
pub(crate) const ERR_TERMINAL_NOT_A_FILE: &str = "urn:kb:errors:terminal-not-a-file";
/// `urn:kb:errors:terminal-outside-root` — the path names a place outside
/// the terminal's working area.
pub(crate) const ERR_TERMINAL_OUTSIDE_ROOT: &str = "urn:kb:errors:terminal-outside-root";
/// `urn:kb:errors:terminal-unknown-root` — the request named a
/// `browse:<n>` root that is not in `[terminal.files] browse_roots`.
pub(crate) const ERR_TERMINAL_UNKNOWN_ROOT: &str = "urn:kb:errors:terminal-unknown-root";
/// `urn:kb:errors:terminal-denied` — the path is on the runner's hard deny
/// list (dotenv files, private keys, git objects).
pub(crate) const ERR_TERMINAL_DENIED: &str = "urn:kb:errors:terminal-denied";
/// `urn:kb:errors:terminal-runner-too-old` — the runner does not know what
/// the request needs (version skew): here the `browse_roots` field or the
/// `fs_recent` op, in `routes::terms::set_meta` the `set_meta` op.
pub(crate) const ERR_TERMINAL_RUNNER_TOO_OLD: &str = "urn:kb:errors:terminal-runner-too-old";

/// Longest `path` accepted, in bytes (the Linux `PATH_MAX`, as in the runner).
pub(crate) const PATH_MAX_BYTES: usize = 4096;

/// Longest download file name carried in `Content-Disposition`, in bytes.
pub(crate) const DOWNLOAD_NAME_MAX_BYTES: usize = 120;

#[derive(Debug, Deserialize)]
pub struct PathQuery {
    path: Option<String>,
    root: Option<String>,
    // FILERECENT: `recent=1` switches `ls` to the agent-written-files walk.
    recent: Option<String>,
}

/// Validate the request-shaped parts shared by both routes. Nothing here
/// touches the runner: a bad value is a 400 with the runner never dialled.
// The Err arm IS the ready-to-send refusal response (the gate's own shape).
#[allow(clippy::result_large_err)]
fn parse_query(
    query: Result<Query<PathQuery>, QueryRejection>,
    require_path: bool,
) -> Result<(String, String), Response<Body>> {
    let Ok(Query(q)) = query else {
        return Err(bad_request("invalid query"));
    };
    let root = match q.root.as_deref() {
        None | Some("cwd") => "cwd".to_string(),
        Some("up") => "up".to_string(),
        Some(other) if parse_browse_index(other).is_some() => other.to_string(),
        Some(_) => return Err(bad_request("root must be `cwd`, `up` or `browse:<n>`")),
    };
    let path = q.path.unwrap_or_default();
    if require_path && path.is_empty() {
        return Err(bad_request("path is required"));
    }
    if path.len() > PATH_MAX_BYTES {
        return Err(bad_request("path is longer than 4096 bytes"));
    }
    if path.contains('\0') {
        return Err(bad_request("path contains a NUL byte"));
    }
    Ok((root, path))
}

/// The index of a `browse:<n>` root: canonical decimal, at most three
/// digits, no sign or leading zero (the runner's own grammar).
pub(crate) fn parse_browse_index(root: &str) -> Option<usize> {
    let n = root.strip_prefix("browse:")?;
    let canonical = !n.is_empty()
        && n.len() <= 3
        && n.bytes().all(|b| b.is_ascii_digit())
        && (n == "0" || !n.starts_with('0'));
    if canonical {
        n.parse().ok()
    } else {
        None
    }
}

/// What the relay knows about the extra browse roots for one request.
struct Roots {
    /// The labels of every configured root (empty = none configured).
    labels: Vec<BrowseRootLabel>,
    /// The list to send the runner: every configured root for a
    /// `browse:<n>` request, empty otherwise.
    sent: Vec<String>,
}

/// The basename shown for a root: its last path component, never a path.
fn root_label(path: &str) -> String {
    path.rsplit('/')
        .find(|seg| !seg.is_empty())
        .unwrap_or("root")
        .to_string()
}

/// Read the live `browse_roots` and judge `root` against it. A
/// `browse:<n>` whose index is not configured is a 404 `unknown-root`
/// without the runner being dialled.
// The Err arm IS the ready-to-send refusal response (the gate's own shape).
#[allow(clippy::result_large_err)]
async fn roots_for(state: &KbHandles, root: &str) -> Result<Roots, Response<Body>> {
    let all = state.config.read().await.terminal.browse_root_strings();
    let labels = all
        .iter()
        .enumerate()
        .map(|(i, p)| BrowseRootLabel {
            index: i as u32,
            label: root_label(p),
        })
        .collect();
    let sent = match parse_browse_index(root) {
        None => Vec::new(),
        Some(n) if n < all.len() => all,
        Some(_) => return Err(unknown_root()),
    };
    Ok(Roots { labels, sent })
}

fn unknown_root() -> Response<Body> {
    no_store(crate::terminal::gate::Problem::response(
        ERR_TERMINAL_UNKNOWN_ROOT,
        StatusCode::NOT_FOUND,
        "Not Found",
        "that location is not configured".to_string(),
    ))
}

/// 501: the runner predates `browse_roots` and rejected the request.
pub(crate) fn runner_too_old() -> Response<Body> {
    no_store(crate::terminal::gate::Problem::response(
        ERR_TERMINAL_RUNNER_TOO_OLD,
        StatusCode::NOT_IMPLEMENTED,
        "Not Implemented",
        "update kb-termd".to_string(),
    ))
}

/// What an old runner's `bad-request` says to a request that carries the
/// `browse_roots` field (serde's `deny_unknown_fields` wording) ...
const OLD_RUNNER_UNKNOWN_FIELD: &str = "unknown field `browse_roots`";
/// ... or to a `browse:<n>` root (the pre-BROWSEROOT `Root::parse` text; the
/// current wording, which also names `browse:<n>`, must NOT match).
const OLD_RUNNER_ROOT_WORDING: &str = "root must be `cwd` or `up`";

/// The refusal for a runner `err`: a `bad-request` to a request that
/// carried extra roots is version skew ONLY when its message is the old
/// runner's own (an unknown `browse_roots` field or the old root grammar);
/// every other `bad-request` stays a 400 carrying the runner's message.
fn refusal(code: &str, message: &str, sent: &[String]) -> Response<Body> {
    if is_old_runner_refusal(code, message, sent) {
        return runner_too_old();
    }
    runner_err(code, message)
}

fn is_old_runner_refusal(code: &str, message: &str, sent: &[String]) -> bool {
    code == "bad-request"
        && !sent.is_empty()
        && (message.contains(OLD_RUNNER_UNKNOWN_FIELD) || message.contains(OLD_RUNNER_ROOT_WORDING))
}

/// Map a failed runner call to its response (never carries the socket path).
pub(crate) fn failure(e: RunnerError) -> Response<Body> {
    match e {
        RunnerError::Unavailable | RunnerError::Timeout => runner_down(),
        RunnerError::TooLarge | RunnerError::BadReply => runner_bad_reply(),
    }
}

/// `GET /api/terms/{id}/ls`.
pub async fn ls(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    query: Result<Query<PathQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let recent = query.as_ref().ok().and_then(|q| q.0.recent.clone());
    let (root, path) = match parse_query(query, false) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Some(flag) = recent {
        // FILERECENT: the walk's root is always the launch cwd, so it takes
        // no path and no other root; anything else is a 400 and the runner
        // is never dialled.
        if flag != "1" {
            return bad_request("recent must be `1`");
        }
        if !path.is_empty() || root != "cwd" {
            return bad_request("recent takes no path or root");
        }
        return recent_answer(&state, id).await;
    }
    let roots = match roots_for(&state, &root).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let runner = runner_for(&state).await;
    let req = RunnerRequest::FsLs {
        id,
        root,
        path,
        browse_roots: roots.sent.clone(),
    };
    match runner.call(&req).await {
        Err(e) => failure(e),
        Ok(RunnerReply::Err { code, message }) => refusal(&code, &message, &roots.sent),
        Ok(RunnerReply::Ok { data }) => match serde_json::from_value::<TermLsAnswer>(data) {
            Ok(mut answer) => {
                // The labels come from config on every answer, never from
                // the runner (it carries no such field).
                answer.browse_roots = (!roots.labels.is_empty()).then_some(roots.labels);
                no_store(axum::Json(answer).into_response())
            }
            Err(_) => runner_bad_reply(),
        },
    }
}

/// What an old runner's `bad-request` says to the `fs_recent` op (serde's
/// unknown-variant wording for the op name).
const OLD_RUNNER_UNKNOWN_RECENT: &str = "unknown variant `fs_recent`";

/// True iff a runner `bad-request` is the old-runner unknown-op answer.
fn is_unknown_recent_op(code: &str, message: &str) -> bool {
    code == "bad-request" && message.contains(OLD_RUNNER_UNKNOWN_RECENT)
}

/// `GET /api/terms/{id}/ls?recent=1`: ask the runner for the files written
/// in the launch working directory since the session started.
async fn recent_answer(state: &Arc<KbHandles>, id: String) -> Response<Body> {
    let runner = runner_for(state).await;
    match runner.call(&RunnerRequest::FsRecent { id }).await {
        Err(e) => failure(e),
        Ok(RunnerReply::Err { code, message }) => {
            if is_unknown_recent_op(&code, &message) {
                runner_too_old()
            } else {
                runner_err(&code, &message)
            }
        }
        Ok(RunnerReply::Ok { data }) => match serde_json::from_value::<TermRecentAnswer>(data) {
            Ok(answer) => no_store(axum::Json(answer).into_response()),
            Err(_) => runner_bad_reply(),
        },
    }
}

/// The state of one streamed download between chunk pulls.
struct Pull {
    runner: UnixRunner,
    id: String,
    root: String,
    path: String,
    /// The extra browse roots to send with every chunk request.
    browse_roots: Vec<String>,
    /// Offset of the next chunk to ask the runner for.
    offset: u64,
    size: u64,
    mtime_unix: i64,
    /// The first chunk, fetched before the headers were committed.
    first: Option<Vec<u8>>,
}

/// The body stream: the already-fetched first chunk, then one runner call
/// per remaining chunk, each started only when the previous one was taken.
fn chunks(pull: Pull) -> impl futures::Stream<Item = Result<Bytes, std::io::Error>> {
    futures::stream::unfold(Some(pull), |state| async move {
        let mut p = state?;
        if let Some(first) = p.first.take() {
            p.offset += first.len() as u64;
            return Some((Ok(Bytes::from(first)), Some(p)));
        }
        if p.offset >= p.size {
            return None;
        }
        let want = (p.size - p.offset).min(CHUNK_MAX_BYTES as u64);
        let reply = p
            .runner
            .fs_get_in(&p.id, &p.root, &p.path, p.offset, want, &p.browse_roots)
            .await;
        match reply {
            Ok(FsGetReply::Chunk { head, bytes })
                if head.size == p.size
                    && head.mtime_unix == p.mtime_unix
                    && bytes.len() as u64 == want =>
            {
                p.offset += want;
                Some((Ok(Bytes::from(bytes)), Some(p)))
            }
            _ => Some((
                Err(std::io::Error::other(
                    "the file changed or the runner failed mid-transfer",
                )),
                None,
            )),
        }
    })
}

/// `GET /api/terms/{id}/file`.
pub async fn file(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    query: Result<Query<PathQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let (root, path) = match parse_query(query, true) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let roots = match roots_for(&state, &root).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let runner = runner_for(&state).await;
    let (head, bytes) = match runner
        .fs_get_in(&id, &root, &path, 0, CHUNK_MAX_BYTES as u64, &roots.sent)
        .await
    {
        Err(e) => return failure(e),
        Ok(FsGetReply::Err { code, message }) => return refusal(&code, &message, &roots.sent),
        Ok(FsGetReply::Chunk { head, bytes }) => (head, bytes),
    };
    // The runner enforces the cap too; this is the relay's own backstop.
    if head.size > FILE_MAX_BYTES {
        return payload_too_large("file is over the 32 MiB download cap");
    }
    // The first chunk must be the whole file or a full chunk of it; anything
    // else means the file changed under the read.
    if bytes.len() as u64 != head.size.min(CHUNK_MAX_BYTES as u64) {
        return runner_bad_reply();
    }
    let name = download_name(if head.name.is_empty() {
        &path
    } else {
        &head.name
    });
    let size = head.size;
    let body = if size == 0 {
        Body::empty()
    } else {
        Body::from_stream(chunks(Pull {
            runner,
            id,
            root,
            path,
            browse_roots: roots.sent,
            offset: 0,
            size,
            mtime_unix: head.mtime_unix,
            first: Some(bytes),
        }))
    };
    download_response(size, &name, body)
}

// ------------------------------------------------------------ kept originals

/// Largest stub file read when locating a kept original (a stub is a few
/// hundred bytes plus at most 64 KiB of inlined text).
const STUB_MAX_BYTES: u64 = 512 * 1024;

/// The one 404 every kept-original failure answers with: unknown id, an id
/// of another kb, a document that is not a file stub, a missing or
/// mismatching blob, an unconfigured files corpus. Byte-identical across
/// the cases so the route is no existence oracle.
fn kept_not_found() -> Response<Body> {
    no_store(crate::terminal::gate::Problem::response(
        crate::terminal::gate::ERR_TERMINAL_NOT_FOUND,
        StatusCode::NOT_FOUND,
        "Not Found",
        "no such kept file".to_string(),
    ))
}

/// The value of `<meta name="{name}" content="...">` in a stub's `<head>`,
/// HTML-unescaped. Only the head is searched, so inlined text (which is
/// escaped and lives in the body) can never forge a value.
fn stub_meta(html: &str, name: &str) -> Option<String> {
    let head = &html[..html.find("</head>")?];
    let needle = format!("<meta name=\"{name}\" content=\"");
    let start = head.find(&needle)? + needle.len();
    let raw = &head[start..start + head[start..].find('"')?];
    Some(
        raw.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&amp;", "&"),
    )
}

/// The sibling `<stem>.<ext>.kbblob` (ext: 1-8 of `[a-z0-9]`) among `names`,
/// the file names of the stub's directory. A single one is taken. Of several
/// (the same bytes kept under another ending), the one with the ending of
/// `page_name` (the stub's `kb-upload-name`), as the store works it out.
/// `None` when there is none, or several and that does not choose.
fn sibling_blob_name<'a>(names: &'a [String], stem: &str, page_name: &str) -> Option<&'a str> {
    let mut found: Vec<(&str, &str)> = Vec::new();
    for fname in names {
        let Some(ext) = fname
            .strip_prefix(stem)
            .and_then(|r| r.strip_prefix('.'))
            .and_then(|r| r.strip_suffix(".kbblob"))
        else {
            continue;
        };
        let ext_ok = (1..=8).contains(&ext.len())
            && ext
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        if !ext_ok {
            continue;
        }
        found.push((fname.as_str(), ext));
    }
    match found[..] {
        [(only, _)] => Some(only),
        _ if page_name.is_empty() => None,
        _ => {
            let (_, _, want) = kb_core::filestore::name_parts(page_name);
            found
                .iter()
                .find(|(_, ext)| *ext == want)
                .map(|(fname, _)| *fname)
        }
    }
}

/// The names in `dir` that are valid UTF-8 (the only ones a blob can have).
fn dir_names(dir: &std::path::Path) -> Option<Vec<String>> {
    Some(
        std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect(),
    )
}

/// The path of the stub's sibling blob (see [`sibling_blob_name`]); `None`
/// otherwise. Not read, not hashed.
fn sibling_blob(dir: &std::path::Path, stem: &str, page_name: &str) -> Option<std::path::PathBuf> {
    let names = dir_names(dir)?;
    Some(dir.join(sibling_blob_name(&names, stem, page_name)?))
}

/// Locate and read the kept original for the stub at `row_path` (the
/// indexed path of the document an artifact id resolved to) under the
/// files corpus `source_root`. `None` for anything that is not exactly a
/// file stub with one intact sibling blob.
fn read_kept(
    source_root: &std::path::Path,
    row_path: &str,
    category: Option<&str>,
) -> Option<(Vec<u8>, String)> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    if category != Some("upload") {
        return None;
    }
    let root = std::fs::canonicalize(source_root).ok()?;
    let stub = std::fs::canonicalize(row_path).ok()?;
    if !stub.starts_with(&root) || stub.extension().and_then(|e| e.to_str()) != Some("html") {
        return None;
    }
    let mut html = String::new();
    std::fs::File::open(&stub)
        .ok()?
        .take(STUB_MAX_BYTES)
        .read_to_string(&mut html)
        .ok()?;
    if stub_meta(&html, "kb-category")? != "upload" {
        return None;
    }
    let sha = stub_meta(&html, "kb-upload-sha256")?;
    if sha.len() != 64
        || !sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let name = stub_meta(&html, "kb-upload-name").unwrap_or_default();
    let stem = stub.file_stem()?.to_str()?.to_string();
    if !stem.starts_with(&sha[..12]) {
        return None;
    }
    let blob = sibling_blob(stub.parent()?, &stem, &name)?;
    let meta = std::fs::symlink_metadata(&blob).ok()?;
    if !meta.is_file() || meta.len() > FILE_MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(&blob)
        .ok()?
        .take(FILE_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > FILE_MAX_BYTES || hex::encode(Sha256::digest(&bytes)) != sha {
        return None;
    }
    Some((bytes, name))
}

/// `GET /api/terms/{id}/kept/{artifact_id}` — the verbatim original of a
/// file kept in the files corpus. `{id}` is only a terminal-shaped
/// namespace (validated, never matched to the stub's own terminal). The
/// path is derived ONLY from `{artifact_id}`: the configured files kb's
/// storage row, whose path must sit beneath that kb's source root, end
/// `.html`, and be a file stub (`kb-category: upload` with a sha-256 the
/// blob bytes must match). No query or caller path is read.
pub async fn kept_blob(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, artifact_id)): Path<(String, String)>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let kb = state
        .config
        .read()
        .await
        .terminal
        .files_kb()
        .map(str::to_string);
    let Some(ctx) = kb.and_then(|n| {
        state
            .kbs
            .iter()
            .find(|(k, _)| k.as_str() == n)
            .map(|(_, c)| c)
    }) else {
        return kept_not_found();
    };
    if artifact_id.is_empty()
        || artifact_id.len() > 64
        || !artifact_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return kept_not_found();
    }
    let Ok(Some(row)) = ctx.storage.get_by_id(artifact_id).await else {
        return kept_not_found();
    };
    let root = ctx.source_path.clone();
    let read = tokio::task::spawn_blocking(move || {
        read_kept(&root, &row.path, row.kb_category.as_deref())
    })
    .await;
    match read {
        Ok(Some((bytes, name))) => {
            let len = bytes.len() as u64;
            download_response(len, &download_name(&name), Body::from(bytes))
        }
        _ => kept_not_found(),
    }
}

// -------------------------------------------------------- kept list (FXKEPT)

/// `urn:kb:errors:terminal-kept-list-failed` — the files corpus could not be
/// enumerated or read for the kept list.
pub(crate) const ERR_TERMINAL_KEPT_LIST_FAILED: &str = "urn:kb:errors:terminal-kept-list-failed";

/// Default and largest page of the kept list.
const KEPT_LIST_DEFAULT: usize = 50;
const KEPT_LIST_MAX: usize = 200;
/// The most `upload` rows the list ever walks (newest first). More rows than
/// this and the answer says `truncated`; the SPA mirrors the number in its
/// caption. The storage read (`list_newest_by_category`) pushes the `upload`
/// category filter into lance, projects three columns and keeps a bounded
/// heap of `KEPT_ROWS_CAP + 1` rows. Lance cannot order-and-limit in the
/// scan, so every `upload` row is still visited, but only that heap is ever
/// held: the bound is memory and allocation, not scan I/O.
pub const KEPT_ROWS_CAP: usize = 1000;

/// The same bound for `?term=`: the files of one terminal are looked for
/// among this many of the newest rows (an id, a path and a time each). Only
/// the stubs in that terminal's own folder are then opened.
const KEPT_TERM_SCAN: usize = 100_000;

// One kept file, read from its stub artifact's own `<meta>` head. No blob
// byte is read or hashed to build it. The stub records the terminal id and,
// when one was verified at the time, the session; there is no project here.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, serde::Serialize)]
pub struct KeptFile {
    // The stub's artifact id (the `kept/{artifact_id}` door takes it).
    pub id: String,
    pub name: String,
    pub size: u64,
    // Unix seconds: the stub's indexed mtime.
    pub kept_at: i64,
    pub term_id: Option<String>,
    // The session verified in that terminal when the file was kept. Absent
    // when there was none, and on files kept before it was recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session_id: Option<String>,
    pub mime: Option<String>,
    pub sha256: String,
    // The stub's path relative to the files corpus (the permalink tail).
    pub stub_rel: String,
    // Whether the text content was inlined (and so is searchable).
    pub indexed: bool,
}

// The kept list answer.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, serde::Serialize)]
pub struct KeptFilesAnswer {
    pub items: Vec<KeptFile>,
    pub next_cursor: Option<String>,
    // The files kb the rows belong to.
    pub kb: String,
    // True when the corpus holds more kept rows than [`KEPT_ROWS_CAP`] and
    // the oldest were left out. Absent when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub truncated: bool,
}

#[derive(Debug, Deserialize)]
pub struct KeptQuery {
    limit: Option<String>,
    cursor: Option<String>,
    /// Only the files of this terminal. It need not run, nor be known.
    term: Option<String>,
}

/// The store keeps every file at `<year>/<month>/<terminal>/`, so a row's
/// folder tells the terminal without opening the stub.
fn in_folder_of(path: &str, term: &str) -> bool {
    std::path::Path::new(path)
        .parent()
        .and_then(|dir| dir.file_name())
        .is_some_and(|name| name == term)
}

/// An opaque cursor: the hex of `"{mtime}:{id}"` of the last row returned.
fn encode_cursor(mtime: i64, id: &str) -> String {
    hex::encode(format!("{mtime}:{id}"))
}

fn decode_cursor(raw: &str) -> Option<(i64, String)> {
    let text = String::from_utf8(hex::decode(raw).ok()?).ok()?;
    let (m, id) = text.split_once(':')?;
    let id_ok = !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !id_ok {
        return None;
    }
    Some((m.parse::<i64>().ok()?, id.to_string()))
}

/// Read one stub into a list row; `None` for anything that is not exactly an
/// intact file stub under the files corpus root (lane-wise drop), and for a
/// stub whose original is gone or ambiguous (no one regular-file sibling
/// `.kbblob`): such a row would only offer a download that 404s, so it is
/// skipped, not listed. `dirs` memoises directory listings for one walk.
fn read_kept_row(
    root: &std::path::Path,
    id: &str,
    row_path: &str,
    mtime: i64,
    dirs: &mut std::collections::HashMap<std::path::PathBuf, Option<Vec<String>>>,
) -> Option<KeptFile> {
    use std::io::Read;
    let stub = std::fs::canonicalize(row_path).ok()?;
    if !stub.starts_with(root) || stub.extension().and_then(|e| e.to_str()) != Some("html") {
        return None;
    }
    let mut html = String::new();
    std::fs::File::open(&stub)
        .ok()?
        .take(STUB_MAX_BYTES)
        .read_to_string(&mut html)
        .ok()?;
    if stub_meta(&html, "kb-category")? != "upload" {
        return None;
    }
    let sha256 = stub_meta(&html, "kb-upload-sha256")?;
    if sha256.len() != 64
        || !sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let name = stub_meta(&html, "kb-upload-name")?;
    if name.is_empty() {
        return None;
    }
    let size = stub_meta(&html, "kb-upload-size")?.parse::<u64>().ok()?;
    let stem = stub.file_stem()?.to_str()?;
    let dir = stub.parent()?;
    let names = dirs
        .entry(dir.to_path_buf())
        .or_insert_with(|| dir_names(dir))
        .as_deref()?;
    let blob = dir.join(sibling_blob_name(names, stem, &name)?);
    if !std::fs::symlink_metadata(&blob).ok()?.is_file() {
        return None;
    }
    let term_id = stub_meta(&html, "kb-upload-term").filter(|t| is_valid_term_id(t));
    let session_id = stub_meta(&html, "kb-upload-session")
        .filter(|s| kb_core::filestore::valid_upload_session(s));
    let mime = stub_meta(&html, "kb-upload-mime").filter(|m| !m.is_empty());
    let body = &html[html.find("</head>")?..];
    let indexed = body.contains("<pre id=\"content\">");
    let stub_rel = stub
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|c| c.as_os_str().to_str().map(str::to_string))
        .collect::<Option<Vec<_>>>()?
        .join("/");
    Some(KeptFile {
        id: id.to_string(),
        name,
        size,
        kept_at: mtime,
        term_id,
        session_id,
        mime,
        sha256,
        stub_rel,
        indexed,
    })
}

/// `GET /api/terms/files/kept?limit=&cursor=&term=` — the files kept in the
/// files corpus, newest first; with `term`, those of that terminal alone,
/// however many newer ones others have. Rows come from the files kb's own storage (category
/// `upload`) and each stub's `<meta>` head; nothing new is stored. Gated by
/// `gate_read` like every terminal GET (token callers refused, no loopback
/// bypass). An unset or unloaded `[terminal.files] kb` is the keep route's
/// typed `terminal-files-not-configured` refusal.
pub async fn kept_list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    query: Result<Query<KeptQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let Ok(Query(q)) = query else {
        return bad_request("invalid query");
    };
    let limit = match q.limit.as_deref() {
        None => KEPT_LIST_DEFAULT,
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) if (1..=KEPT_LIST_MAX).contains(&n) => n,
            _ => return bad_request("limit must be between 1 and 200"),
        },
    };
    let after = match q.cursor.as_deref() {
        None => None,
        Some(raw) => match decode_cursor(raw) {
            Some(c) => Some(c),
            None => return bad_request("invalid cursor"),
        },
    };
    let term = q.term;
    if term.as_deref().is_some_and(|t| !is_valid_term_id(t)) {
        return bad_request("invalid terminal id");
    }
    let cap = if term.is_some() {
        KEPT_TERM_SCAN
    } else {
        KEPT_ROWS_CAP
    };
    let kb = state
        .config
        .read()
        .await
        .terminal
        .files_kb()
        .map(str::to_string);
    let Some((kb_name, ctx)) = kb.and_then(|n| {
        state
            .kbs
            .iter()
            .find(|(k, _)| k.as_str() == n)
            .map(|(k, c)| (k.as_str().to_string(), c))
    }) else {
        return no_store(crate::terminal::gate::Problem::response(
            crate::terminal::upload::ERR_TERMINAL_FILES_NOT_CONFIGURED,
            StatusCode::CONFLICT,
            "Conflict",
            "no files corpus is configured ([terminal.files] kb)".to_string(),
        ));
    };
    let Ok(newest) = ctx.storage.list_newest_by_category("upload", cap).await else {
        return no_store(crate::terminal::gate::Problem::response(
            ERR_TERMINAL_KEPT_LIST_FAILED,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "the files corpus could not be listed".to_string(),
        ));
    };
    // Newest first; equal mtimes break on the id so a cursor is total. The
    // cap applies before the cursor, on every page, so a cursor into the
    // cut-off region is an empty page that still says `truncated`.
    let truncated = newest.truncated;
    let mut rows = newest.rows;
    if let Some(term) = &term {
        rows.retain(|(_, _, path)| in_folder_of(path, term));
    }
    if let Some((cm, cid)) = after {
        rows.retain(|(m, id, _)| *m < cm || (*m == cm && id.as_str() > cid.as_str()));
    }
    let source = ctx.source_path.clone();
    let read = tokio::task::spawn_blocking(move || {
        let root = std::fs::canonicalize(&source).ok()?;
        let mut items: Vec<KeptFile> = Vec::new();
        let mut more = false;
        let mut dirs = std::collections::HashMap::new();
        for (mtime, id, path) in &rows {
            let Some(item) = read_kept_row(&root, id, path, *mtime, &mut dirs) else {
                continue;
            };
            if term.is_some() && item.term_id != term {
                continue;
            }
            if items.len() == limit {
                more = true;
                break;
            }
            items.push(item);
        }
        Some((items, more))
    })
    .await;
    let Ok(Some((items, more))) = read else {
        return no_store(crate::terminal::gate::Problem::response(
            ERR_TERMINAL_KEPT_LIST_FAILED,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "the files corpus could not be read".to_string(),
        ));
    };
    let next_cursor = if more {
        items.last().map(|i| encode_cursor(i.kept_at, &i.id))
    } else {
        None
    };
    let answer = KeptFilesAnswer {
        items,
        next_cursor,
        kb: kb_name,
        truncated,
    };
    no_store(axum::Json(answer).into_response())
}

/// The one shape every download answer has.
pub(crate) fn download_response(size: u64, name: &str, body: Body) -> Response<Body> {
    let mut resp = Response::new(body);
    *resp.status_mut() = StatusCode::OK;
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(v) = HeaderValue::from_str(&content_disposition(name)) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    resp
}

/// The sanitised download file name for `raw` (a file name or a path):
/// its final component with path separators, control and format characters
/// (bidi overrides, zero-width), quotes and backslashes removed, at most
/// [`DOWNLOAD_NAME_MAX_BYTES`] bytes, and `download` when nothing usable is
/// left (also for `.` and `..`).
pub(crate) fn download_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut name: String = last
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    *c,
                    '"' | '\\'
                        | '/'
                        | '\u{200B}'..='\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        })
        .collect();
    while name.len() > DOWNLOAD_NAME_MAX_BYTES {
        name.pop();
    }
    let name = name.trim().to_string();
    if name.is_empty() || name == "." || name == ".." {
        "download".to_string()
    } else {
        name
    }
}

/// `attachment; filename="<ascii>"; filename*=UTF-8''<pct>` for an
/// already sanitised `name`. The plain `filename` keeps ASCII only (every
/// other character becomes `_`, as does `%` and `;`); the extended one
/// carries the exact UTF-8 name, percent-encoded outside RFC 5987's
/// `attr-char`.
pub(crate) fn content_disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| {
            if (c.is_ascii_graphic() && !matches!(c, '%' | ';' | '"' | '\\')) || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut pct = String::with_capacity(name.len() * 3);
    for b in name.bytes() {
        let attr_char = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            );
        if attr_char {
            pct.push(b as char);
        } else {
            pct.push_str(&format!("%{b:02X}"));
        }
    }
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{pct}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_old_runners_own_bad_request_is_version_skew() {
        let sent = vec!["/srv/a".to_string()];
        let none: Vec<String> = Vec::new();
        for m in [
            "unknown field `browse_roots`, expected one of `id`, `root`, `path`",
            "root must be `cwd` or `up`",
        ] {
            assert!(is_old_runner_refusal("bad-request", m, &sent), "{m}");
            // No roots sent: never a skew claim.
            assert!(!is_old_runner_refusal("bad-request", m, &none), "{m}");
            // Another code is never skew.
            assert!(!is_old_runner_refusal("io", m, &sent), "{m}");
        }
        for m in [
            "path contains a NUL byte",
            "root must be `cwd`, `up` or `browse:<n>`",
            "unknown field `other`",
            "",
        ] {
            assert!(!is_old_runner_refusal("bad-request", m, &sent), "{m}");
        }
    }

    #[test]
    fn download_names_are_a_sanitised_final_component() {
        for (raw, want) in [
            ("report.pdf", "report.pdf"),
            ("../a\"b.html", "ab.html"),
            ("dir/sub/x.txt", "x.txt"),
            ("..\\..\\evil.exe", "evil.exe"),
            ("a\u{0}b\u{7}c\n.txt", "abc.txt"),
            ("\u{202E}txt.exe", "txt.exe"),
            ("zero\u{200B}width.txt", "zerowidth.txt"),
            ("", "download"),
            ("..", "download"),
            (".", "download"),
            ("dir/", "download"),
            ("   ", "download"),
            ("\"\"", "download"),
            ("caffè è.txt", "caffè è.txt"),
            (".env", ".env"),
        ] {
            assert_eq!(download_name(raw), want, "{raw:?}");
        }
        let long = "x".repeat(500);
        assert_eq!(download_name(&long).len(), DOWNLOAD_NAME_MAX_BYTES);
        // The cut lands on a character boundary.
        let wide = "è".repeat(100);
        let cut = download_name(&wide);
        assert!(cut.len() <= DOWNLOAD_NAME_MAX_BYTES && cut.chars().all(|c| c == 'è'));
    }

    #[test]
    fn content_disposition_is_attachment_with_an_ascii_and_a_utf8_name() {
        assert_eq!(
            content_disposition("report.pdf"),
            "attachment; filename=\"report.pdf\"; filename*=UTF-8''report.pdf"
        );
        assert_eq!(
            content_disposition("caffè 50%;x.txt"),
            "attachment; filename=\"caff_ 50__x.txt\"; filename*=UTF-8''caff%C3%A8%2050%25%3Bx.txt"
        );
        // Whatever the name, the value is one valid header and starts `attachment`.
        for raw in ["a\"b", "x\r\ny", "\u{202E}", "é", "a b;c"] {
            let v = content_disposition(&download_name(raw));
            assert!(v.starts_with("attachment; filename=\""), "{v}");
            assert!(HeaderValue::from_str(&v).is_ok(), "{v}");
            assert!(!v.contains('\n') && !v.contains('\r'), "{v}");
        }
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn sibling_blob_needs_exactly_one_well_formed_blob_for_the_stem() {
        // One intact blob.
        let n = names(&["aa.html", "aa.txt.kbblob", "bb.txt.kbblob"]);
        assert_eq!(sibling_blob_name(&n, "aa", "aa.txt"), Some("aa.txt.kbblob"));
        // None at all (the ghost row).
        assert_eq!(
            sibling_blob_name(&names(&["aa.html"]), "aa", "aa.txt"),
            None
        );
        // One blob is taken whatever the name says.
        assert_eq!(sibling_blob_name(&n, "aa", "aa.pdf"), Some("aa.txt.kbblob"));
        // Of two, the one with the page name's ending, by the store's rule.
        let two = names(&["aa.txt.kbblob", "aa.pdf.kbblob"]);
        assert_eq!(
            sibling_blob_name(&two, "aa", "Aa.PDF"),
            Some("aa.pdf.kbblob")
        );
        assert_eq!(
            sibling_blob_name(&two, "aa", "aa.txt"),
            Some("aa.txt.kbblob")
        );
        // Neither ending, or no name: still ambiguous.
        for name in ["aa.zip", "aa", ""] {
            assert_eq!(sibling_blob_name(&two, "aa", name), None, "{name:?}");
        }
        // A name without an ending is stored as `.bin`.
        let bin = names(&["aa.bin.kbblob", "aa.txt.kbblob"]);
        assert_eq!(sibling_blob_name(&bin, "aa", "aa"), Some("aa.bin.kbblob"));
        // Malformed extensions never count: empty, too long, upper case, dotted.
        for bad in [
            "aa..kbblob",
            "aa.abcdefghi.kbblob",
            "aa.TXT.kbblob",
            "aa.t.x.kbblob",
        ] {
            assert_eq!(
                sibling_blob_name(&names(&[bad]), "aa", "aa.txt"),
                None,
                "{bad}"
            );
        }
        // A malformed sibling does not make a good one ambiguous.
        let mixed = names(&["aa.TXT.kbblob", "aa.txt.kbblob"]);
        assert_eq!(
            sibling_blob_name(&mixed, "aa", "aa.txt"),
            Some("aa.txt.kbblob")
        );
        // A longer stem sharing the prefix is not this stem's blob.
        assert_eq!(
            sibling_blob_name(&names(&["aab.txt.kbblob"]), "aa", "aa.txt"),
            None
        );
    }

    #[test]
    fn truncated_is_on_the_wire_only_when_true() {
        let mk = |truncated| KeptFilesAnswer {
            items: Vec::new(),
            next_cursor: None,
            kb: "files".to_string(),
            truncated,
        };
        let off = serde_json::to_value(mk(false)).unwrap();
        assert!(off.get("truncated").is_none(), "{off}");
        let on = serde_json::to_value(mk(true)).unwrap();
        assert_eq!(on["truncated"], true);
    }
}
