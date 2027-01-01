//! SPA serving — serves `web/dist/` static files at the parent origin.
//!
//! Two responsibilities:
//! 1. **Asset requests** (`/assets/...`, `/logomark.svg`, `/fonts/...`,
//!    anything with an extension) get the file directly with a long
//!    `Cache-Control: public, max-age=31536000, immutable` (Vite hashes
//!    the asset filenames so they're safe to cache forever). Those under
//!    `/assets/` are sent ready-compressed when the browser accepts it
//!    ([`crate::precompressed`]), and mostly from memory
//!    ([`crate::web_files`]). Each carries an `ETag`, so a browser that asks
//!    again for what it has gets a 304.
//! 2. **Client-routed requests** (`/`, `/settings`, `/a/{kb}/{id}`, any
//!    URL the React Router knows about) get `dist/index.html` with
//!    `Cache-Control: no-cache` so the SPA shell is always re-validated.
//!
//! When the daemon was started without a SPA dist (no `web/dist` next to
//! the binary, no `KB_SPA_DIST` env var), we fall through with a friendly
//! 404 — this lets cargo-test runs of the daemon work without needing
//! the SPA to be built. The Playwright tests build it before booting.
//!
//! Every HTML response refuses to be framed ([`NO_FRAMING_CSP`]): a click
//! inside a framed copy of the SPA carries the operator's authority, so a
//! page that could frame it could borrow that click. The one page made to be
//! framed is `sketch.html`, which is sandboxed instead ([`SKETCH_CSP`]).

use crate::precompressed::Form;
use crate::state::KbHandles;
use crate::web_files::WebFiles;
use axum::{
    body::Body,
    extract::{ConnectInfo, State},
    http::{header, HeaderMap, HeaderValue, Response, StatusCode, Uri},
    response::IntoResponse,
};
use kb_core::types::KbName;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

/// `Content-Security-Policy` of every HTML response except the sketch page.
const NO_FRAMING_CSP: &str = "frame-ancestors 'none'";

/// The sketch page renders attacker-shaped text with a large third-party
/// renderer. The SPA frames it with `sandbox="allow-scripts"`, but another
/// embedder can leave that attribute out, so the response carries the same
/// sandbox itself: the page has an opaque origin whoever opens it.
const SKETCH_CSP: &str = "sandbox allow-scripts; frame-ancestors 'self'";

/// The sketch page's path inside the SPA dist.
const SKETCH_PAGE: &str = "sketch.html";

/// How much of the corpus a permalink's shell may show its caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CorpusView {
    /// Nothing: no lookup at all, the bytes of `/`.
    Hidden,
    /// Title, description and moved path, with the kb's outbound redactions.
    Redacted,
    /// The same, as stored (a loopback caller).
    Full,
}

/// Decide [`CorpusView`] for one request. The SPA fallback sits outside the
/// `/api` layers, but the shell of a permalink carries what `/api` serves, so
/// it asks the same two questions: would the Host guard refuse this name (a
/// rebound page, or a trusted proxy forwarding an unlisted one), and would
/// `auth_bearer` admit this caller.
fn corpus_view(state: &KbHandles, peer: IpAddr, headers: &HeaderMap, uri: &Uri) -> CorpusView {
    use crate::middleware::{caller_is_admitted, effective_host_name_of, host_refused_for_peer};
    if host_refused_for_peer(
        effective_host_name_of(headers, uri),
        Some(peer),
        &state.origin,
    ) || !caller_is_admitted(&state.auth, Some(peer), headers)
    {
        return CorpusView::Hidden;
    }
    if crate::scrub::looks_non_loopback(Some(peer), headers, &state.origin.trusted_proxies.load()) {
        CorpusView::Redacted
    } else {
        CorpusView::Full
    }
}

/// Parent-origin SPA fallback. Called only when the request didn't match
/// `/api/*` AND the Host header isn't an artifact subdomain (the
/// dispatcher in `dispatch.rs` does that branching).
pub async fn serve(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: Uri,
) -> Response<Body> {
    let Some(spa_dist) = state.spa_dist.as_ref() else {
        return spa_unavailable();
    };
    let raw_path = uri.path();

    // Reject any path containing `..` segments outright. The SPA's
    // legitimate routes never use `..`, and `read_asset`'s canonicalize
    // check already prevents real escapes — this just stops us from
    // accidentally serving the shell for a request that obviously means
    // to traverse.
    if raw_path.split('/').any(|s| s == "..") {
        return not_found();
    }

    let trimmed = raw_path.trim_start_matches('/');
    let query = uri.query();
    let view = || corpus_view(&state, peer.ip(), &headers, &uri);
    if has_extension(trimmed) {
        match serve_file(&state, spa_dist, trimmed, &headers).await {
            Some(resp) => resp,
            // A `.html`-suffixed path that isn't a real asset can still
            // be a client route — a single-file artifact permalink
            // (`/a/{kb}/research/index.html`) or the multi-page sub-route
            // `/a/{kb}/{id}/{page}.html` (postMessage-driven, v0.6) both end
            // in `.html`. Serve the SPA shell (with OG meta) so React Router
            // can handle it; genuine missing assets elsewhere still 404.
            None if is_client_route(trimmed) => {
                serve_artifact_shell(spa_dist, &state, trimmed, query, view()).await
            }
            // A project can be named after a folder with a dot in it.
            None if is_window_entry(trimmed) => window_shell(spa_dist, trimmed).await,
            None => not_found(),
        }
    } else if is_client_route(trimmed) {
        // Extensionless artifact permalink (`/a/{kb}/some-artifact`).
        serve_artifact_shell(spa_dist, &state, trimmed, query, view()).await
    } else {
        window_shell(spa_dist, trimmed).await
    }
}

/// Read the web files into memory, on the blocking pool. Stops between two
/// files once the daemon shuts down.
pub(crate) fn spawn_load(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    let shutdown = state.shutdown.subscribe();
    let files = Arc::clone(&state.web_files);
    let dist = state.spa_dist.clone();
    drop(state);
    tokio::task::spawn_blocking(move || {
        if let Some(dist) = dist {
            files.load(&dist, || *shutdown.borrow());
        }
    })
}

/// The file `rel` of the `dist`, from memory or else from the disk. All of it
/// on the blocking pool: a cold read on a busy disk would otherwise hold a
/// worker that has other requests to answer.
async fn serve_file(
    state: &KbHandles,
    spa_dist: &Path,
    rel: &str,
    request: &HeaderMap,
) -> Option<Response<Body>> {
    let files = Arc::clone(&state.web_files);
    let (root, rel, request) = (spa_dist.to_path_buf(), rel.to_string(), request.clone());
    let answer =
        tokio::task::spawn_blocking(move || find_or_read(&files, &root, &rel, &request)).await;
    let (resp, stale) = match answer {
        Ok(answer) => answer,
        Err(e) => {
            tracing::warn!(error = %e, "a web file was not read");
            return None;
        }
    };
    if stale {
        // Nobody waits for it, and it holds nothing but the files and a path.
        let files = Arc::clone(&state.web_files);
        let root = spa_dist.to_path_buf();
        drop(tokio::task::spawn_blocking(move || {
            files.load(&root, || false)
        }));
    }
    resp
}

/// The answer for the file `rel`, and whether `files` should be loaded again.
fn find_or_read(
    files: &WebFiles,
    root: &Path,
    rel: &str,
    request: &HeaderMap,
) -> (Option<Response<Body>>, bool) {
    let found = files.find(root, rel, request);
    let resp = match found.form {
        Some(form) => Some(file_response(Path::new(rel), form, request)),
        None => read_asset(root, &root.join(rel), request),
    };
    (resp, found.stale)
}

/// [`serve_shell`] on the blocking pool.
async fn plain_shell(spa_dist: &Path) -> Response<Body> {
    let dist = spa_dist.to_path_buf();
    tokio::task::spawn_blocking(move || serve_shell(&dist))
        .await
        .unwrap_or_else(|_| not_found())
}

/// How the shell names the manifest of kb itself (`web/index.html`).
const MANIFEST_HREF: &str = r#"href="/manifest.webmanifest""#;

/// The shell; under the address of a window that is an app of its own it names
/// that app's manifest. In the first bytes, because Chrome reads the link before
/// the page has run. The link comes from the address alone: no lookup, and nobody
/// learns from it whether there is such a window.
async fn window_shell(spa_dist: &Path, trimmed: &str) -> Response<Body> {
    let Some(href) = crate::terminal::window_app::manifest_href(trimmed) else {
        return plain_shell(spa_dist).await;
    };
    let dist = spa_dist.to_path_buf();
    let read = tokio::task::spawn_blocking(move || read_shell_bytes(&dist)).await;
    let Ok(Some(bytes)) = read else {
        return not_found();
    };
    let own = format!(r#"href="{}""#, escape_html_attr(&href));
    let html = String::from_utf8_lossy(&bytes).replacen(MANIFEST_HREF, &own, 1);
    html_no_cache(html.into_bytes())
}

/// Deadline for the permalink shell's storage lookups (the live-hit probe and,
/// on a miss, the moves chain). The storage actor handles a lookup only between
/// two writes, so a busy kb (bulk reindex, ingest) queues these behind them;
/// without a deadline the navigation gets no response at all for as long as
/// that lasts. The lookups are an enhancement (OG meta, moved-path 301), so a
/// slow one degrades to the plain shell instead of stalling the page.
const SHELL_LOOKUP_DEADLINE: Duration = Duration::from_millis(750);

/// What the permalink lookup decided for `a/{kb}/{source_rel}`.
#[derive(Debug, PartialEq, Eq)]
enum ShellLookup {
    /// The path is not live but the moves log maps it: 301 here.
    Redirect(String),
    /// Resolved artifact: splice this `<meta>` block into the shell head.
    Meta(String),
    /// Unknown kb/path, lookup error, or the deadline fired: plain shell.
    Plain,
}

/// Run `lookup` under `deadline`; a timeout is `Plain` (and logged), never an
/// error and never a wait. Trade-off, stated plainly: if the lookup times out
/// for a MOVED artifact, the old URL gets the plain shell instead of the 301;
/// the SPA's `docs/by-path` fetch does not follow the moves log, so that tab
/// shows not-found until the URL is requested again once the actor is idle
/// (then the 301 fires). Serving the live-artifact majority a prompt shell was
/// judged better than a 503 for every permalink during a busy spell.
async fn lookup_with_deadline<F>(deadline: Duration, kb: &str, path: &str, lookup: F) -> ShellLookup
where
    F: std::future::Future<Output = ShellLookup>,
{
    let started = std::time::Instant::now();
    match tokio::time::timeout(deadline, lookup).await {
        Ok(v) => v,
        Err(_) => {
            tracing::warn!(
                kb,
                path,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "permalink shell lookup timed out; serving plain shell (no OG meta, no moves redirect)"
            );
            ShellLookup::Plain
        }
    }
}

/// Serve the SPA shell for an artifact permalink (`/a/{kb}/{source_rel}`) with
/// per-artifact OpenGraph + description `<meta>` injected into the static
/// `<head>` (OG1). The permalink is a byte-for-byte static shell, so client
/// `useDocumentTitle` is invisible to crawlers / unfurlers — we look the
/// artifact up at request time and splice escaped meta server-side. Best-effort
/// throughout: any miss (no dist, unknown kb, artifact not found) AND any slow
/// lookup (`SHELL_LOOKUP_DEADLINE`) falls back to the plain shell — meta is an
/// enhancement, never a failure mode.
///
/// A caller `view` hides the corpus from gets the plain shell before any
/// lookup, so neither the bytes nor the timing tell a real path from a miss.
async fn serve_artifact_shell(
    spa_dist: &Path,
    state: &KbHandles,
    trimmed: &str,
    query: Option<&str>,
    view: CorpusView,
) -> Response<Body> {
    if view == CorpusView::Hidden {
        return plain_shell(spa_dist).await;
    }
    // ONE bounded lookup: F3b moves 301 when the live doc is gone but the
    // moves table knows a new source-rel, else the OG meta for the live doc.
    let kb_seg = trimmed
        .strip_prefix("a/")
        .and_then(|r| r.split_once('/'))
        .map_or("", |(k, _)| k);
    let decision = lookup_with_deadline(
        SHELL_LOOKUP_DEADLINE,
        kb_seg,
        trimmed,
        shell_lookup(state, trimmed, query, view),
    )
    .await;
    let tags = match decision {
        ShellLookup::Redirect(location) => {
            return Response::builder()
                .status(StatusCode::MOVED_PERMANENTLY)
                .header(header::LOCATION, location.as_str())
                .body(Body::empty())
                .unwrap_or_else(|_| not_found());
        }
        ShellLookup::Meta(tags) => Some(tags),
        ShellLookup::Plain => None,
    };

    // Read the shell from the mtime-guarded cache, on the blocking pool. The
    // per-request OG splice (#34) stays: we splice onto the cached bytes
    // rather than re-reading from disk.
    let dist = spa_dist.to_path_buf();
    let read = tokio::task::spawn_blocking(move || read_shell_bytes(&dist)).await;
    let Ok(Some(bytes)) = read else {
        return not_found();
    };
    let body = match tags {
        Some(tags) => inject_head_meta(&String::from_utf8_lossy(&bytes), &tags).into_bytes(),
        None => bytes.as_ref().clone(),
    };
    html_no_cache(body)
}

/// The permalink's storage lookups, folded into one future so a single
/// deadline bounds them all: one `get_by_source_path` (shared by the live-hit
/// check and the OG meta — it used to be issued twice), then on a miss the
/// moves chain. NOTE: the source-rel segment is used verbatim (no
/// percent-decode) — real artifact paths are URL-safe, and a path with escaped
/// bytes simply misses the lookup and gets the plain shell.
async fn shell_lookup(
    state: &KbHandles,
    trimmed: &str,
    query: Option<&str>,
    view: CorpusView,
) -> ShellLookup {
    let Some(rest) = trimmed.strip_prefix("a/") else {
        return ShellLookup::Plain;
    };
    let Some((kb_seg, source_rel)) = rest.split_once('/') else {
        return ShellLookup::Plain;
    };
    if source_rel.is_empty() {
        return ShellLookup::Plain;
    }
    let Ok(kb_name) = KbName::new(kb_seg) else {
        return ShellLookup::Plain;
    };
    let Some(ctx) = state.kbs.get(&kb_name) else {
        return ShellLookup::Plain;
    };
    // `get_by_source_path` matches the stored CANONICAL ABSOLUTE path (#27 — the
    // `path` column holds `canonical_abs`, despite the method name), so resolve
    // the URL's source-relative segment against the kb's source root first.
    let abs = kb_core::paths::canonical_abs(&ctx.source_path.join(source_rel));
    let doc = match ctx
        .storage
        .get_by_source_path(abs.to_string_lossy().into_owned())
        .await
        .ok()
        .flatten()
    {
        // Live hit → no redirect; OG meta for it.
        Some(d) => d,
        None => {
            let Some((new_id, new_rel)) = kb_core::relocate::moves_lookup(&ctx.storage, source_rel)
                .await
                .ok()
                .flatten()
            else {
                return ShellLookup::Plain;
            };
            if new_rel != source_rel {
                // Percent-encode each path segment (mirror
                // web/src/lib/artifactHref.ts) so spaces/% in new_rel produce
                // a valid Location header. docs.rs redirects use hex ids only
                // — no encoding needed there.
                let enc_rel = encode_source_rel_for_location(&new_rel);
                let mut location = format!("/a/{kb_seg}/{enc_rel}");
                if let Some(q) = query.filter(|q| !q.is_empty()) {
                    location.push('?');
                    location.push_str(q);
                }
                return ShellLookup::Redirect(location);
            }
            match ctx.storage.get_by_id(new_id).await.ok().flatten() {
                Some(d) => d,
                None => return ShellLookup::Plain,
            }
        }
    };
    // Prefer the authored one-line `kb-summary`; else the body excerpt.
    let description = doc.kb_summary.as_deref().or(doc.summary.as_deref());
    let rules = match view {
        CorpusView::Full => None,
        CorpusView::Redacted | CorpusView::Hidden => ctx.outbound.as_deref(),
    };
    ShellLookup::Meta(redacted_meta_tags(&doc.title, description, rules))
}

/// [`artifact_meta_tags`] over text the kb's outbound redactions have run on.
/// Redaction comes first: a rule is written against the document's own text,
/// not its HTML-escaped form, and what it inserts must be escaped too.
fn redacted_meta_tags(
    title: &str,
    description: Option<&str>,
    rules: Option<&kb_core::scrub::OutboundCache>,
) -> String {
    use kb_core::reader_html::redact_text;
    let title = redact_text(title, rules);
    let description = description.map(|d| redact_text(d, rules));
    artifact_meta_tags(&title, description.as_deref())
}

/// Encode each `/`-separated segment of a source-rel for a Location path
/// (RFC 3986 unreserved left bare — same set as `encodeURIComponent` for
/// typical path bytes: alnum + `-_.~`).
fn encode_source_rel_for_location(rel: &str) -> String {
    rel.split('/')
        .map(percent_encode_path_segment)
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn percent_encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// Build the `<meta>` block for an artifact. All values are HTML-attribute
/// escaped (XSS-safe — title/summary come from user-edited artifact metadata).
fn artifact_meta_tags(title: &str, description: Option<&str>) -> String {
    let t = escape_html_attr(title);
    let mut s = String::new();
    s.push_str(&format!("<meta property=\"og:title\" content=\"{t}\">"));
    s.push_str("<meta property=\"og:type\" content=\"article\">");
    if let Some(d) = description {
        let d = escape_html_attr(d);
        s.push_str(&format!("<meta name=\"description\" content=\"{d}\">"));
        s.push_str(&format!(
            "<meta property=\"og:description\" content=\"{d}\">"
        ));
    }
    s
}

/// Splice `tags` immediately before `</head>`. No-op (returns the input) if the
/// shell has no `</head>` — we never corrupt the document. Only the parent
/// `<head>` is touched; the kb-prompt `<template>` convention (#5) is never in
/// the SPA shell, so there's nothing to scrub here.
fn inject_head_meta(html: &str, tags: &str) -> String {
    match html.find("</head>") {
        Some(idx) => {
            let mut out = String::with_capacity(html.len() + tags.len());
            out.push_str(&html[..idx]);
            out.push_str(tags);
            out.push_str(&html[idx..]);
            out
        }
        None => html.to_string(),
    }
}

/// HTML-attribute escape for splice-safety. Mirrors the minimal escape set used
/// across kb-core (`meta_edit`/`iframe`): `& < > "`.
fn escape_html_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn html_no_cache(body: Vec<u8>) -> Response<Body> {
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    refuse_framing(resp.headers_mut());
    resp
}

/// `X-Frame-Options` is for browsers that do not read `frame-ancestors`.
fn refuse_framing(headers: &mut HeaderMap) {
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(NO_FRAMING_CSP),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
}

/// True for SPA client routes that can legitimately carry a file
/// extension. Only `/a/{kb}/{id}/{splat}` does — its splat is a
/// sub-page filename like `01-timeline.html`.
fn is_client_route(trimmed: &str) -> bool {
    trimmed.starts_with("a/")
}

/// `/w/p/{project}` and `/w/g/{group}`: the way into a window that is about
/// one project or one named group. The page goes on at `/terminals` at once. With
/// a slash behind it the window stays there, as an app ([`window_shell`]).
fn is_window_entry(trimmed: &str) -> bool {
    trimmed.starts_with("w/p/") || trimmed.starts_with("w/g/")
}

fn read_asset(root: &Path, candidate: &Path, request: &HeaderMap) -> Option<Response<Body>> {
    let resolved = candidate.canonicalize().ok()?;
    let root_canonical = root.canonicalize().ok()?;
    if !resolved.starts_with(&root_canonical) {
        return None;
    }
    let rel = resolved.strip_prefix(&root_canonical).unwrap_or(&resolved);
    let form = if is_hashed(rel) {
        Form::best(&resolved, request)?
    } else {
        Form::plain(&resolved)?
    };
    Some(file_response(rel, form, request))
}

/// Vite emits content-hashed filenames for everything in /assets,
/// so they're safe to cache forever. Other assets (logomark.svg,
/// fonts, etc.) get a shorter window.
fn is_hashed(rel: &Path) -> bool {
    rel.starts_with("assets")
}

/// The answer that carries `form` of the file `rel` of the `dist`. The same
/// whether it came from memory or from the disk.
fn file_response(rel: &Path, form: Form, request: &HeaderMap) -> Response<Body> {
    let hashed = is_hashed(rel);
    let mut headers = HeaderMap::new();
    let ct = super::guess_content_type(rel);
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    if ct.starts_with("text/html") {
        if rel == Path::new(SKETCH_PAGE) {
            headers.insert(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(SKETCH_CSP),
            );
        } else {
            refuse_framing(&mut headers);
        }
    }
    let cache = if rel
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("webmanifest"))
    {
        // The PWA manifest is the unhashed install descriptor — keep it
        // revalidated (like the shell) so manifest edits propagate promptly
        // instead of sitting in a 1h browser/installed-app cache.
        "no-cache"
    } else if hashed {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    // The sandboxed drawing frame (`/sketch.html`, see `SKETCH_CSP`) has an
    // opaque origin, so its module graph is a CORS-mode load of these files:
    // without this header the frame never runs. The build output is public and
    // is served without credentials, so `*` exposes nothing a plain `<script src>`
    // could not already load.
    if hashed {
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
        // On the plain answer too: a shared cache must not hand it, or a copy,
        // to a client that asked for the other.
        headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    }
    form.answer(request, headers)
}

fn serve_shell(spa_dist: &Path) -> Response<Body> {
    match read_shell_bytes(spa_dist) {
        Some(bytes) => html_no_cache(bytes.as_ref().clone()),
        None => not_found(),
    }
}

/// mtime-guarded cache of the SPA `index.html` bytes. The shell was re-read
/// from disk (blocking `std::fs::read` on the tokio worker) on every
/// parent-origin page load and every artifact permalink; caching drops that
/// to a single `metadata()` stat per request. Live `web/dist/index.html`
/// swaps (bind-mount redeploy without a daemon restart) stay visible: when
/// the file's mtime changes the cache is refreshed. Single-slot, keyed on
/// `(path, mtime)` — a daemon has one `spa_dist`, and multiple in-process
/// daemons share the same path/file so the slot never serves stale bytes.
struct ShellCache {
    path: PathBuf,
    mtime: SystemTime,
    bytes: Arc<Vec<u8>>,
}

static SHELL_CACHE: OnceLock<Mutex<Option<ShellCache>>> = OnceLock::new();

/// Return the SPA shell bytes, from cache when the file's mtime is unchanged.
/// `None` if `index.html` can't be read. The `std::sync::Mutex` is never held
/// across an `.await` (this fn is sync and returns before any await).
fn read_shell_bytes(spa_dist: &Path) -> Option<Arc<Vec<u8>>> {
    let shell = spa_dist.join("index.html");
    // A missing/unreadable mtime forces a fresh read (never serve stale when
    // freshness can't be verified) — degrades to the pre-cache behavior.
    let mtime = std::fs::metadata(&shell)
        .ok()
        .and_then(|m| m.modified().ok());
    let cell = SHELL_CACHE.get_or_init(|| Mutex::new(None));
    if let Some(mtime) = mtime {
        let guard = cell.lock().unwrap();
        if let Some(c) = guard.as_ref() {
            if c.path == shell && c.mtime == mtime {
                return Some(c.bytes.clone());
            }
        }
    }
    let bytes = Arc::new(std::fs::read(&shell).ok()?);
    if let Some(mtime) = mtime {
        let mut guard = cell.lock().unwrap();
        *guard = Some(ShellCache {
            path: shell,
            mtime,
            bytes: bytes.clone(),
        });
    }
    Some(bytes)
}

fn has_extension(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some()
}

fn not_found() -> Response<Body> {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

fn spa_unavailable() -> Response<Body> {
    let body = serde_json::json!({
        "type": "urn:kb:errors:spa-unavailable",
        "title": "SPA not built",
        "status": 404,
        "detail": "The daemon was started without a SPA dist. Build with `cd web && npm run build` and restart, or set KB_SPA_DIST.",
    });
    let mut resp = (StatusCode::NOT_FOUND, axum::Json(body)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    resp
}

/// Resolve the SPA dist directory at startup. Order:
///   1. `KB_SPA_DIST` env var (absolute path)
///   2. `web/dist` relative to the current working directory
///   3. `<exe dir>/../share/kb/web/dist` — the layout the release tarball and
///      the container image share (`$PREFIX/bin/kb` beside
///      `$PREFIX/share/kb/web/dist`), so an installed binary finds its UI
///      with no env var and no checkout
///   4. None — daemon serves API only; SPA paths return 404.
pub fn resolve_spa_dist() -> Option<PathBuf> {
    resolve_spa_dist_from(
        std::env::var("KB_SPA_DIST").ok(),
        std::env::current_dir().ok(),
        std::env::current_exe().ok(),
    )
}

/// Pure core of [`resolve_spa_dist`]: every input explicit so the precedence
/// is unit-testable without touching process-global state.
pub(crate) fn resolve_spa_dist_from(
    env: Option<String>,
    cwd: Option<PathBuf>,
    exe: Option<PathBuf>,
) -> Option<PathBuf> {
    let has_index = |p: &PathBuf| p.join("index.html").is_file();
    if let Some(p) = env {
        let pb = PathBuf::from(p);
        if has_index(&pb) {
            return Some(pb);
        }
    }
    if let Some(cwd) = cwd {
        let candidate = cwd.join("web").join("dist");
        if has_index(&candidate) {
            return Some(candidate);
        }
    }
    if let Some(exe) = exe {
        // Try the path as launched, then the symlink-resolved one (a
        // `~/.local/bin/kb` symlink into `$PREFIX/bin`).
        let mut exes = vec![exe.clone()];
        if let Ok(real) = std::fs::canonicalize(&exe) {
            if real != exe {
                exes.push(real);
            }
        }
        for e in exes {
            if let Some(prefix) = e.parent().and_then(|bin| bin.parent()) {
                let candidate = prefix.join("share").join("kb").join("web").join("dist");
                if has_index(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // v044-F2: exe-relative SPA candidate (release tarball layout).
    #[test]
    fn spa_dist_resolves_next_to_the_executable_and_respects_precedence() {
        let root = tempfile::tempdir().unwrap();
        let dist = root.path().join("share/kb/web/dist");
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(dist.join("index.html"), "<html></html>").unwrap();
        let exe = root.path().join("bin/kb");
        let empty_cwd = tempfile::tempdir().unwrap();

        // No env, no ./web/dist: the share/ candidate next to bin/ wins.
        assert_eq!(
            resolve_spa_dist_from(None, Some(empty_cwd.path().into()), Some(exe.clone())),
            Some(dist.clone())
        );
        // An env var that points at a real dist beats it...
        let env_dist = tempfile::tempdir().unwrap();
        std::fs::write(env_dist.path().join("index.html"), "x").unwrap();
        assert_eq!(
            resolve_spa_dist_from(
                Some(env_dist.path().display().to_string()),
                Some(empty_cwd.path().into()),
                Some(exe.clone())
            ),
            Some(env_dist.path().to_path_buf())
        );
        // ...and so does ./web/dist.
        let cwd = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(cwd.path().join("web/dist")).unwrap();
        std::fs::write(cwd.path().join("web/dist/index.html"), "x").unwrap();
        assert_eq!(
            resolve_spa_dist_from(None, Some(cwd.path().into()), Some(exe.clone())),
            Some(cwd.path().join("web/dist"))
        );
        // A share/ dir without index.html is not a dist.
        std::fs::remove_file(dist.join("index.html")).unwrap();
        assert_eq!(
            resolve_spa_dist_from(None, Some(empty_cwd.path().into()), Some(exe)),
            None
        );
    }

    const SHELL: &str =
        "<html><head><title>kb</title></head><body><div id=\"root\"></div></body></html>";

    // invariant:34 deadline: a lookup that never completes (a wedged storage
    // actor) must yield the plain shell within the deadline, not hang.
    #[tokio::test]
    async fn wedged_lookup_degrades_to_plain_shell_within_deadline() {
        let started = std::time::Instant::now();
        let out = lookup_with_deadline(
            Duration::from_millis(50),
            "kb",
            "a/kb/x.html",
            std::future::pending::<ShellLookup>(),
        )
        .await;
        assert_eq!(out, ShellLookup::Plain);
        assert!(started.elapsed() < Duration::from_millis(1500));
    }

    // invariant:34 deadline: a lookup that finishes in time is passed through
    // untouched (OG meta and the moves redirect are not swallowed).
    #[tokio::test]
    async fn prompt_lookup_is_passed_through() {
        let meta = lookup_with_deadline(Duration::from_secs(5), "kb", "p", async {
            ShellLookup::Meta("<meta>".into())
        })
        .await;
        assert_eq!(meta, ShellLookup::Meta("<meta>".into()));
        let redir = lookup_with_deadline(Duration::from_secs(5), "kb", "p", async {
            ShellLookup::Redirect("/a/kb/y".into())
        })
        .await;
        assert_eq!(redir, ShellLookup::Redirect("/a/kb/y".into()));
    }

    // invariant:34 og-meta-splice
    #[test]
    fn injects_og_meta_before_head_close() {
        let tags = artifact_meta_tags("My Doc", Some("A one-line gloss"));
        let out = inject_head_meta(SHELL, &tags);
        assert!(out.contains("<meta property=\"og:title\" content=\"My Doc\">"));
        assert!(out.contains("<meta property=\"og:type\" content=\"article\">"));
        assert!(out.contains("<meta name=\"description\" content=\"A one-line gloss\">"));
        assert!(out.contains("<meta property=\"og:description\" content=\"A one-line gloss\">"));
        // Spliced INSIDE the head (before </head>), body untouched.
        assert!(out.find("og:title").unwrap() < out.find("</head>").unwrap());
        assert!(out.contains("<body><div id=\"root\"></div></body>"));
    }

    #[test]
    fn shell_cache_serves_cached_bytes_and_refreshes_on_mtime_change() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let shell = dir.path().join("index.html");
        std::fs::write(&shell, b"<html><head></head><body>v1</body></html>").unwrap();

        let first = read_shell_bytes(dir.path()).expect("read v1");
        assert!(first.windows(2).any(|w| w == b"v1"));
        // Second read with an unchanged file returns the same cached Arc.
        let second = read_shell_bytes(dir.path()).expect("read cached");
        assert!(Arc::ptr_eq(&first, &second));

        // Rewrite with a strictly newer mtime → cache must refresh.
        let newer = SystemTime::now() + std::time::Duration::from_secs(5);
        {
            let mut f = std::fs::File::create(&shell).unwrap();
            f.write_all(b"<html><head></head><body>v2</body></html>")
                .unwrap();
        }
        std::fs::File::open(&shell)
            .unwrap()
            .set_modified(newer)
            .unwrap();
        let third = read_shell_bytes(dir.path()).expect("read v2");
        assert!(third.windows(2).any(|w| w == b"v2"));
        assert!(!Arc::ptr_eq(&second, &third));
    }

    // invariant:34 xss-escape
    #[test]
    fn escapes_xss_in_meta_values() {
        let tags = artifact_meta_tags(
            "<script>alert(1)</script>",
            Some("quote \" amp & lt < gt >"),
        );
        // No raw angle brackets / quotes from the artifact values survive into
        // the attribute — only our own tag syntax.
        assert!(!tags.contains("<script>"));
        assert!(tags.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(tags.contains("&quot;"));
        assert!(tags.contains("&amp;"));
        assert!(tags.contains("lt &lt; gt &gt;"));
    }

    fn header_of<'a>(resp: &'a Response<Body>, name: &str) -> Option<&'a str> {
        resp.headers().get(name).and_then(|v| v.to_str().ok())
    }

    #[test]
    fn every_html_response_but_the_sketch_page_refuses_framing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        for file in [
            "index.html",
            "sketch.html",
            "other.htm",
            "sub/sketch.html",
            "assets/app-1.js",
        ] {
            std::fs::write(root.join(file), "x").unwrap();
        }
        let asset =
            |rel: &str| read_asset(root, &root.join(rel), &HeaderMap::new()).expect("asset served");

        for (what, resp) in [
            ("shell", serve_shell(root)),
            ("index.html", asset("index.html")),
            ("other.htm", asset("other.htm")),
            // Only the build's own top-level page is the sketch frame.
            ("sub/sketch.html", asset("sub/sketch.html")),
        ] {
            assert_eq!(
                header_of(&resp, "content-security-policy"),
                Some("frame-ancestors 'none'"),
                "{what}"
            );
            assert_eq!(header_of(&resp, "x-frame-options"), Some("DENY"), "{what}");
        }

        let sketch = asset("sketch.html");
        assert_eq!(
            header_of(&sketch, "content-security-policy"),
            Some("sandbox allow-scripts; frame-ancestors 'self'")
        );
        assert_eq!(header_of(&sketch, "x-frame-options"), None);

        let js = asset("assets/app-1.js");
        assert_eq!(header_of(&js, "content-security-policy"), None);
        assert_eq!(header_of(&js, "access-control-allow-origin"), Some("*"));
    }

    /// A small build: a script with both copies, one with only the gzip copy, a
    /// file without any, a font, and pages that are never held.
    fn build() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["assets", "fonts"] {
            std::fs::create_dir(dir.path().join(sub)).unwrap();
        }
        for (file, bytes) in [
            ("assets/main-1.js", "script"),
            ("assets/main-1.js.br", "script as br"),
            ("assets/main-1.js.gz", "script as gz"),
            ("assets/old-1.js", "old"),
            ("assets/old-1.js.gz", "old as gz"),
            ("assets/pic-1.svg", "<svg/>"),
            ("fonts/text.woff2", "font"),
            ("sketch.html", "sketch"),
            ("logomark.svg", "<svg/>"),
            ("manifest.webmanifest", "{}"),
        ] {
            std::fs::write(dir.path().join(file), bytes).unwrap();
        }
        dir
    }

    fn asking(accept: &str, known: Option<&HeaderValue>) -> HeaderMap {
        let mut request = HeaderMap::new();
        request.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_str(accept).unwrap(),
        );
        if let Some(known) = known {
            request.insert(header::IF_NONE_MATCH, known.clone());
        }
        request
    }

    async fn body(resp: Response<Body>) -> String {
        let bytes = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn an_app_of_a_window_names_its_own_manifest_in_the_first_html() {
        // The link as `web/index.html` has it, or the swap finds nothing.
        let real = include_str!("../../../../web/index.html");
        assert_eq!(real.matches(MANIFEST_HREF).count(), 1);
        let dist = tempfile::tempdir().unwrap();
        let shell = format!("<head><link rel=\"manifest\" {MANIFEST_HREF}></head>");
        std::fs::write(dist.path().join("index.html"), &shell).unwrap();
        let page = |path: &'static str| {
            let root = dist.path().to_path_buf();
            async move { body(window_shell(&root, path).await).await }
        };
        assert_eq!(
            page("w/p/my%20site/terminals").await,
            "<head><link rel=\"manifest\" href=\"/api/windows/p/my%20site/manifest.webmanifest\"></head>"
        );
        for path in ["", "terminals", "w/p/kb", "w/g/g_0123456789ab"] {
            assert_eq!(page(path).await, shell, "{path}");
        }
    }

    #[tokio::test]
    async fn memory_and_disk_give_the_same_answer() {
        let dist = build();
        let root = dist.path();
        let files = WebFiles::default();
        files.load(root, || false);
        for (rel, accept, held, says) in [
            ("assets/main-1.js", "gzip, br", true, "script as br"),
            ("assets/main-1.js", "gzip", false, "script as gz"),
            ("assets/main-1.js", "identity", false, "script"),
            ("assets/old-1.js", "gzip, br", false, "old as gz"),
            ("assets/pic-1.svg", "gzip, br", true, "<svg/>"),
            ("assets/pic-1.svg", "identity", true, "<svg/>"),
            ("fonts/text.woff2", "gzip, br", true, "font"),
            ("sketch.html", "br", false, "sketch"),
            ("logomark.svg", "br", false, "<svg/>"),
            ("manifest.webmanifest", "br", false, "{}"),
        ] {
            let what = format!("{rel} for {accept}");
            let request = asking(accept, None);
            assert_eq!(
                files.find(root, rel, &request).form.is_some(),
                held,
                "{what}"
            );
            let (resp, stale) = find_or_read(&files, root, rel, &request);
            assert!(!stale, "{what}");
            let resp = resp.unwrap();
            let disk = read_asset(root, &root.join(rel), &request).unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "{what}");
            assert_eq!(resp.headers(), disk.headers(), "{what}");
            let etag = resp.headers()[header::ETAG].clone();
            assert_eq!(body(resp).await, says, "{what}");
            assert_eq!(body(disk).await, says, "{what}");

            // Asked again with what it got: a 304 which keeps the rules of the
            // full answer and describes no body.
            let again = asking(accept, Some(&etag));
            let (resp, _) = find_or_read(&files, root, rel, &again);
            let resp = resp.unwrap();
            let disk = read_asset(root, &root.join(rel), &again).unwrap();
            assert_eq!(resp.status(), StatusCode::NOT_MODIFIED, "{what}");
            assert_eq!(resp.headers(), disk.headers(), "{what}");
            assert_eq!(resp.headers()[header::ETAG], etag, "{what}");
            assert!(resp.headers().contains_key(header::CACHE_CONTROL), "{what}");
            for name in ["content-type", "content-encoding"] {
                assert_eq!(header_of(&resp, name), None, "{what}");
            }
            let hashed = rel.starts_with("assets/");
            assert_eq!(header_of(&resp, "vary").is_some(), hashed, "{what}");
            assert_eq!(body(resp).await, "", "{what}");
        }
        // The copy of another coding is not what this browser has.
        let br = asking("br", None);
        let etag = find_or_read(&files, root, "assets/main-1.js", &br)
            .0
            .unwrap();
        let gzip = asking("gzip", Some(&etag.headers()[header::ETAG]));
        let (resp, _) = find_or_read(&files, root, "assets/main-1.js", &gzip);
        assert_eq!(resp.unwrap().status(), StatusCode::OK);
        // The sandbox of the drawing page outlives a revalidation.
        let sketch = find_or_read(&files, root, "sketch.html", &br).0.unwrap();
        let again = asking("br", Some(&sketch.headers()[header::ETAG]));
        let (resp, _) = find_or_read(&files, root, "sketch.html", &again);
        assert_eq!(
            header_of(&resp.unwrap(), "content-security-policy"),
            Some(SKETCH_CSP)
        );
    }

    #[tokio::test]
    async fn a_replaced_build_is_seen_at_once() {
        let dist = build();
        let root = dist.path();
        let files = WebFiles::default();
        let br = asking("br", None);
        // Nothing is held yet: the disk answers, and a load is asked for.
        let (resp, stale) = find_or_read(&files, root, "fonts/text.woff2", &br);
        assert!(stale);
        assert_eq!(body(resp.unwrap()).await, "font");
        files.load(root, || true);
        assert!(files.find(root, "fonts/text.woff2", &br).stale, "stopped");
        files.load(root, || false);

        // A font keeps its name when it changes.
        std::fs::write(root.join("fonts/text.woff2"), "another font").unwrap();
        let (resp, stale) = find_or_read(&files, root, "fonts/text.woff2", &br);
        assert!(stale);
        assert_eq!(body(resp.unwrap()).await, "another font");
        files.load(root, || false);
        assert!(files.find(root, "fonts/text.woff2", &br).form.is_some());

        // Other bytes under the name of a held asset, or of its copy: the rest
        // of a file that was read half-written, or a repair. The times of the
        // folder do not show it.
        for (rel, at) in [
            ("assets/main-1.js", "assets/main-1.js.br"),
            ("assets/pic-1.svg", "assets/pic-1.svg"),
        ] {
            assert!(files.find(root, rel, &br).form.is_some(), "{rel}");
            std::fs::write(root.join(at), "all of the bytes").unwrap();
            let (resp, stale) = find_or_read(&files, root, rel, &br);
            assert!(stale, "{rel}");
            assert_eq!(body(resp.unwrap()).await, "all of the bytes", "{rel}");
            files.load(root, || false);
            let held = files.find(root, rel, &br).form.expect(rel);
            let resp = file_response(Path::new(rel), held, &br);
            assert_eq!(body(resp).await, "all of the bytes", "{rel}");
        }

        // A new build adds and removes names. The clock of a file system can
        // stand still for some milliseconds.
        std::thread::sleep(Duration::from_millis(30));
        std::fs::remove_file(root.join("assets/pic-1.svg")).unwrap();
        std::fs::write(root.join("assets/main-2.js"), "new script").unwrap();
        let (resp, stale) = find_or_read(&files, root, "assets/main-2.js", &br);
        assert!(stale);
        assert_eq!(body(resp.unwrap()).await, "new script");
        assert!(find_or_read(&files, root, "assets/pic-1.svg", &br)
            .0
            .is_none());
    }

    #[test]
    fn memory_opens_no_way_out_of_the_build() {
        let dist = build();
        let root = dist.path();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.js"), "secret").unwrap();
        let link = |to: std::path::PathBuf, at: &str| {
            std::os::unix::fs::symlink(to, root.join(at)).unwrap();
        };
        link(outside.path().join("secret.js"), "assets/link-1.js");
        let files = WebFiles::default();
        files.load(root, || false);
        let br = asking("br", None);
        for rel in [
            "assets/link-1.js",
            "assets/none-1.js",
            "assets/../../secret.js",
            "fonts/../../secret.js",
        ] {
            assert!(find_or_read(&files, root, rel, &br).0.is_none(), "{rel}");
        }

        // A folder that leads elsewhere is not read at all.
        std::fs::remove_dir_all(root.join("fonts")).unwrap();
        link(outside.path().to_path_buf(), "fonts");
        let files = WebFiles::default();
        files.load(root, || false);
        assert!(find_or_read(&files, root, "fonts/secret.js", &br)
            .0
            .is_none());
    }

    #[test]
    fn meta_tags_are_redacted_before_they_are_escaped() {
        let rules = kb_core::scrub::OutboundCache {
            strip_kb_prompt: false,
            rules: vec![kb_core::scrub::CompiledRule {
                // Written against the raw text: `&` is not `&amp;` yet.
                regex: regex::Regex::new("Acme & Co").unwrap(),
                replacement: "<client>".to_string(),
            }],
        };
        let out = redacted_meta_tags(
            "Plan for Acme & Co",
            Some("Acme & Co in one line"),
            Some(&rules),
        );
        assert!(!out.contains("Acme"), "{out}");
        assert!(out.contains("content=\"Plan for &lt;client&gt;\""), "{out}");
        assert!(
            out.contains("content=\"&lt;client&gt; in one line\""),
            "{out}"
        );
        // No rules (a loopback caller): the stored text, escaped.
        let full = redacted_meta_tags("Plan for Acme & Co", None, None);
        assert!(full.contains("Plan for Acme &amp; Co"), "{full}");
    }

    #[test]
    fn omits_description_when_none() {
        let tags = artifact_meta_tags("Title only", None);
        assert!(tags.contains("og:title"));
        assert!(tags.contains("og:type"));
        assert!(!tags.contains("description"));
    }

    #[test]
    fn inject_is_noop_without_head() {
        let html = "<html><body>no head here</body></html>";
        assert_eq!(inject_head_meta(html, "<meta x>"), html);
    }

    #[test]
    fn escape_html_attr_covers_the_set() {
        assert_eq!(escape_html_attr("a&b<c>d\"e"), "a&amp;b&lt;c&gt;d&quot;e");
        assert_eq!(escape_html_attr("plain text"), "plain text");
    }

    /// T8 — path segments with spaces/% are percent-encoded for Location.
    #[test]
    fn encode_source_rel_encodes_space_per_segment() {
        assert_eq!(
            encode_source_rel_for_location("has space.html"),
            "has%20space.html"
        );
        assert_eq!(
            encode_source_rel_for_location("dir/has space.html"),
            "dir/has%20space.html"
        );
        assert_eq!(
            encode_source_rel_for_location("safe-file.html"),
            "safe-file.html"
        );
        // Slash stays a separator; only segments are encoded.
        assert_eq!(
            encode_source_rel_for_location("a b/c d.html"),
            "a%20b/c%20d.html"
        );
    }
}
