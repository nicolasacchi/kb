//! `kb comments watch --path <artifact|folder> [--json] [--once]
//! [--timeout SECS] [--backlog] [--kb NAME]` — Claude-Code-friendly,
//! SSE-driven monitor for new `you`-authored review activity, scoped to
//! one artifact or a whole folder. It surfaces two things:
//!   - new open top-level comments authored by `you`, and
//!   - new replies authored by `you` on **any** comment — the user
//!     responding to Claude, including via a quick-response button.
//!
//! Together they make the loop two-way: Claude posts a comment/choice,
//! the user taps/replies, watch surfaces it, Claude answers in-session.
//!
//! A scope can be a whole folder, which the `/api/events` `?filter=` tokens
//! (`run:`, `kb:`, `artifact:`, `slug:`, `session:`) cannot express, so
//! scoping happens client-side here: we resolve `--path` to a set of artifact ids at
//! startup, subscribe to the event stream, and on each `comments.updated` for an
//! in-scope artifact we GET its review file and surface any item whose
//! key we haven't seen before. An event for an id we don't know is looked up
//! once ([`Scope`]), so a document added to the folder later is followed too. That diff against a "seen" set is what
//! makes the loop echo-safe — Claude's own `reply` is `author: claude`
//! (skipped) and its `resolve` adds no new `you` item, so neither makes
//! the loop react to itself.
//!
//! Designed to be driven inside a Claude `/loop`: `--once` exits after
//! the first surfaced comment (one comment per loop turn), `--timeout`
//! caps the idle wait so a quiet stretch ends the turn cleanly.

use crate::commands::provenance::{self, provenance};
use crate::sse::{open_events_stream, FrameReader};
use anyhow::{anyhow, Context, Result};
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;
use tokio::time::Instant;

/// Backoff schedule on disconnect — mirrors `kb push`.
const BACKOFF_STEPS: &[u64] = &[1, 2, 4, 8, 16, 30];
/// A connection up at least this long resets the backoff on a clean close.
const STABLE_SESSION: Duration = Duration::from_secs(5);

/// Dedupe key for a surfaced item. Comments key on `(aid, comment_id)`;
/// replies on `(aid, reply_id)`. An explicit enum (rather than a
/// `(aid, cid, reply_id)` triple with an empty-string sentinel for "no
/// reply") keeps the two namespaces distinct and collision-free.
#[derive(Clone, PartialEq, Eq, Hash)]
enum SeenKey {
    Comment(String, String),
    Reply(String, String),
}

impl SeenKey {
    /// The same item under `new`, when it belongs to `old`.
    fn under(&self, old: &str, new: &str) -> Option<Self> {
        match self {
            SeenKey::Comment(aid, id) if aid == old => {
                Some(SeenKey::Comment(new.to_string(), id.clone()))
            }
            SeenKey::Reply(aid, id) if aid == old => {
                Some(SeenKey::Reply(new.to_string(), id.clone()))
            }
            _ => None,
        }
    }
}

/// A surfaceable event: a new open `you` top-level comment, or a new `you`
/// reply on any comment. The reply case is what makes the loop two-way —
/// when the user taps a quick-response button (or types a reply) on one of
/// Claude's comments, the SPA appends a `Reply{author: you}` and this
/// surfaces it so Claude can respond in the same session.
#[derive(Clone)]
enum Surfaced {
    Comment(serde_json::Value),
    Reply {
        parent: serde_json::Value,
        reply: serde_json::Value,
    },
}

/// Dedupe key for a surfaced item (pure).
fn seen_key(aid: &str, item: &Surfaced) -> SeenKey {
    match item {
        Surfaced::Comment(c) => SeenKey::Comment(aid.to_string(), comment_id(c).to_string()),
        Surfaced::Reply { reply, .. } => {
            SeenKey::Reply(aid.to_string(), reply_id(reply).to_string())
        }
    }
}

/// The daemon and kb under watch, with one HTTP client for every request.
struct Source<'a> {
    base: &'a str,
    kb: &'a str,
    /// `--daemon` as given, for the printed commands.
    daemon: Option<&'a str>,
    bearer: Option<&'a str>,
    client: reqwest::Client,
    json: bool,
}

/// What the watch follows. `folder` is `None` for a single artifact.
#[derive(Debug, Default)]
struct Scope {
    folder: Option<String>,
    /// `{ artifact_id: source_relative }`.
    docs: BTreeMap<String, String>,
    /// Ids that were looked up and are not in the folder.
    outside: HashSet<String>,
}

impl Scope {
    fn holds(&self, source_rel: &str) -> bool {
        self.folder.as_deref().is_some_and(|f| {
            f.is_empty()
                || source_rel
                    .strip_prefix(f)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }

    /// Is the answer for `id` still open? Never for a single artifact.
    fn is_unknown(&self, id: &str) -> bool {
        self.folder.is_some() && !self.docs.contains_key(id) && !self.outside.contains(id)
    }

    /// Record a looked-up document (`None`: there is none under this id).
    fn learn(&mut self, id: &str, source_rel: Option<String>) {
        match source_rel.filter(|rel| self.holds(rel)) {
            Some(rel) => {
                self.docs.insert(id.to_string(), rel);
            }
            None => {
                self.outside.insert(id.to_string());
            }
        }
    }

    /// An `artifact.indexed` or `artifact.removed` event. A move gives the
    /// document a new id; its comments go along and are not new.
    fn on_artifact_event(&mut self, id: &str, moved_to: Option<&str>, seen: &mut HashSet<SeenKey>) {
        self.outside.remove(id);
        let Some(new_rel) = moved_to else {
            return;
        };
        if self.docs.remove(id).is_none() {
            return;
        }
        if self.folder.is_some() && !self.holds(new_rel) {
            return;
        }
        let new_id = kb_core::ids::ArtifactId::from_path(new_rel);
        let moved: Vec<SeenKey> = seen
            .iter()
            .filter_map(|key| key.under(id, new_id.as_str()))
            .collect();
        seen.extend(moved);
        self.outside.remove(new_id.as_str());
        self.docs
            .insert(new_id.as_str().to_string(), new_rel.to_string());
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    kb: Option<&str>,
    path: &str,
    json: bool,
    once: bool,
    timeout_secs: Option<u64>,
    backlog: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let base = daemon
        .unwrap_or("http://127.0.0.1:4000")
        .trim_end_matches('/');
    let kb_name = crate::http::resolve_default_kb(kb, daemon, bearer).await?;

    let src = Source {
        base,
        kb: &kb_name,
        daemon,
        bearer,
        client: crate::http::client_with_timeout_and_bearer(10, bearer)?,
        json,
    };

    // 1. Resolve the scope. An empty folder is accepted only when the path says
    //    that it is one: without the slash it is more likely a typing error.
    let mut scope = resolve_scope(&src, path).await?;
    if scope.docs.is_empty() && !path.ends_with('/') {
        anyhow::bail!(
            "--path {path:?} matched no artifact or folder in {kb_name} \
             (for a folder that is still empty, end the path with a slash)"
        );
    }
    eprintln!(
        "[kb comments watch] watching {} artifact(s) in {kb_name} (scope: {path})",
        scope.docs.len()
    );

    // 2. Seed the seen-set so the existing backlog isn't re-handled —
    //    unless `--backlog`, in which case emit it first.
    let mut seen: HashSet<SeenKey> = HashSet::new();
    let mut emitted_any = false;
    for (aid, rel) in &scope.docs {
        for item in fetch_surfaceable(&src, aid).await? {
            seen.insert(seen_key(aid, &item));
            if backlog {
                emit(&src, aid, rel, &item);
                emitted_any = true;
            }
        }
    }
    if once && emitted_any {
        return Ok(());
    }

    // 3. Subscribe + reconnect loop (mirrors `kb push`). On each connect
    //    we rescan in-scope reviews so a comment posted during a
    //    reconnect gap is still surfaced.
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    #[cfg(unix)]
    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();

    let mut last_id: Option<String> = None;
    let mut step = 0usize;
    let deadline = timeout_secs.map(|s| Instant::now() + Duration::from_secs(s));

    loop {
        let resume = last_id.clone();
        let started = Instant::now();
        let outcome: Result<WatchExit> = tokio::select! {
            biased;
            _ = &mut ctrl_c => {
                eprintln!("[kb comments watch] received SIGINT; exiting");
                return Ok(());
            }
            _ = async {
                #[cfg(unix)]
                { if let Some(s) = sigterm.as_mut() { s.recv().await; } else { std::future::pending::<()>().await; } }
                #[cfg(not(unix))]
                { std::future::pending::<()>().await; }
            } => {
                eprintln!("[kb comments watch] received SIGTERM; exiting");
                return Ok(());
            }
            o = watch_once(
                &src, resume.as_deref(), &mut scope, &mut seen, once,
                deadline, &mut last_id,
            ) => o,
        };
        match outcome {
            Ok(WatchExit::Done) => return Ok(()),
            Ok(WatchExit::StreamClosed) => {
                let uptime = started.elapsed();
                if uptime >= STABLE_SESSION {
                    step = 0;
                    eprintln!("[kb comments watch] stream closed; reconnecting in 1s …");
                } else {
                    let delay = BACKOFF_STEPS[step.min(BACKOFF_STEPS.len() - 1)];
                    eprintln!("[kb comments watch] stream closed; retrying in {delay}s …");
                    step = (step + 1).min(BACKOFF_STEPS.len() - 1);
                }
            }
            Err(e) => {
                let delay = BACKOFF_STEPS[step.min(BACKOFF_STEPS.len() - 1)];
                eprintln!("[kb comments watch] {e}; retrying in {delay}s …");
                step = (step + 1).min(BACKOFF_STEPS.len() - 1);
            }
        }
        let delay = BACKOFF_STEPS[step.min(BACKOFF_STEPS.len() - 1)];
        // Abort backoff if a signal fires, and respect the idle deadline.
        let sleep = tokio::time::sleep(Duration::from_secs(delay));
        tokio::pin!(sleep);
        tokio::select! {
            biased;
            _ = &mut ctrl_c => return Ok(()),
            _ = sleep_until_opt(deadline) => return Ok(()),
            _ = &mut sleep => {}
        }
    }
}

enum WatchExit {
    /// `--once` satisfied or the idle `--timeout` elapsed — exit 0.
    Done,
    /// The SSE stream closed; the caller reconnects.
    StreamClosed,
}

/// One connected session: drain frames, surface in-scope new comments.
/// Returns `Done` when `--once`/timeout is satisfied, `StreamClosed`
/// when the stream ends (caller reconnects).
#[allow(clippy::too_many_arguments)]
async fn watch_once(
    src: &Source<'_>,
    last_event_id: Option<&str>,
    scope: &mut Scope,
    seen: &mut HashSet<SeenKey>,
    once: bool,
    deadline: Option<Instant>,
    last_id: &mut Option<String>,
) -> Result<WatchExit> {
    let resp = open_events_stream(src.base, src.bearer, last_event_id, "").await?;
    let mut reader = FrameReader::from_response(resp);

    // Rescan the scope on (re)connect to catch anything missed while
    // disconnected. On the very first connect this finds nothing new
    // (seeded above); the seen-set persists across reconnects so old
    // comments/replies are never re-surfaced. The folder is
    // listed again first: the event of a document added meanwhile is lost.
    if let Some(folder) = scope.folder.clone() {
        for (id, rel) in fetch_folder_scope(src, &folder).await? {
            scope.outside.remove(&id);
            scope.docs.insert(id, rel);
        }
    }
    for (aid, rel) in &scope.docs {
        if surface_new(src, aid, rel, seen, once).await? {
            return Ok(WatchExit::Done);
        }
    }

    loop {
        let frame = tokio::select! {
            biased;
            _ = sleep_until_opt(deadline) => return Ok(WatchExit::Done),
            f = reader.next_frame() => f?,
        };
        let Some(frame) = frame else {
            return Ok(WatchExit::StreamClosed);
        };
        if let Some(id) = &frame.id {
            *last_id = Some(id.clone());
        }
        let event = frame.event.as_deref().unwrap_or("");
        let about_artifact = matches!(event, "artifact.indexed" | "artifact.removed");
        if event != "comments.updated" && !about_artifact {
            continue;
        }
        let raw = frame.data.as_deref().unwrap_or("{}");
        let envelope: serde_json::Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[kb comments watch] malformed {event} payload: {e}");
                continue;
            }
        };
        // SSE frames wrap the event data in `{ payload: {...}, ts, v }`;
        // the kb/artifact_id fields live under `payload`. Fall back to
        // the top level so a future flattened emit still parses.
        let payload = envelope.get("payload").unwrap_or(&envelope);
        if payload.get("kb").and_then(|v| v.as_str()) != Some(src.kb) {
            continue;
        }
        let Some(aid) = payload.get("artifact_id").and_then(|v| v.as_str()) else {
            continue;
        };
        if about_artifact {
            let moved_to = payload.get("moved_to").and_then(|v| v.as_str());
            scope.on_artifact_event(aid, moved_to, seen);
            continue;
        }
        if scope.is_unknown(aid) {
            let rel = fetch_source_relative(src, aid).await?;
            scope.learn(aid, rel);
        }
        let Some(rel) = scope.docs.get(aid) else {
            continue; // not in scope
        };
        if surface_new(src, aid, rel, seen, once).await? {
            return Ok(WatchExit::Done);
        }
    }
}

/// Emit what is new on one artifact. `true` when the watch is done (`once`
/// and something was emitted).
async fn surface_new(
    src: &Source<'_>,
    aid: &str,
    source_rel: &str,
    seen: &mut HashSet<SeenKey>,
    once: bool,
) -> Result<bool> {
    for item in fetch_surfaceable(src, aid).await? {
        if surface_if_new(src, seen, aid, source_rel, &item) && once {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Emit a surfaceable item if its key hasn't been seen. Returns `true`
/// when it emitted (i.e. it was new).
fn surface_if_new(
    src: &Source<'_>,
    seen: &mut HashSet<SeenKey>,
    aid: &str,
    source_rel: &str,
    item: &Surfaced,
) -> bool {
    let key = seen_key(aid, item);
    if seen.contains(&key) {
        return false;
    }
    seen.insert(key);
    emit(src, aid, source_rel, item);
    true
}

/// A future that resolves at `deadline`, or never if `None`.
async fn sleep_until_opt(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending::<()>().await,
    }
}

/// Resolve `--path` to a [`Scope`]. Tries the
/// `/lookup` endpoint first (single artifact); on `not_found` falls back
/// to a folder query (`/docs?folder=`), treating the path as a folder.
async fn resolve_scope(src: &Source<'_>, path: &str) -> Result<Scope> {
    let kb_name = src.kb;
    let body = crate::http::get_lookup(Some(src.base), kb_name, path, src.bearer).await?;
    match classify_lookup(&body) {
        LookupKind::Single => {
            let id = body
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("lookup response missing `id`"))?
                .to_string();
            let rel = body
                .get("source_relative")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Ok(Scope {
                docs: BTreeMap::from([(id, rel)]),
                ..Scope::default()
            })
        }
        LookupKind::Ambiguous => anyhow::bail!(
            "--path {path:?} matched multiple artifacts in {kb_name}; \
             pass a full source-relative path, or a folder"
        ),
        LookupKind::NotFound => {
            // Treat the path as a folder (descendant-inclusive).
            let folder = path.trim_end_matches('/');
            Ok(Scope {
                docs: fetch_folder_scope(src, folder).await?,
                folder: Some(folder.to_string()),
                ..Scope::default()
            })
        }
    }
}

enum LookupKind {
    Single,
    Ambiguous,
    NotFound,
}

/// Classify a `/lookup` response by its `kind` field (pure; testable).
fn classify_lookup(body: &serde_json::Value) -> LookupKind {
    match body.get("kind").and_then(|v| v.as_str()) {
        Some("exact") | Some("unique_suffix") => LookupKind::Single,
        Some("ambiguous") => LookupKind::Ambiguous,
        _ => LookupKind::NotFound,
    }
}

/// Enumerate every artifact under `folder` via `/docs?folder=…`, page by page
/// (the daemon caps one page). Oldest first, so a document added meanwhile does
/// not shift the pages.
async fn fetch_folder_scope(src: &Source<'_>, folder: &str) -> Result<BTreeMap<String, String>> {
    let url = format!(
        "{}/api/kb/{}/docs",
        src.base,
        crate::http::encode_path_segment(src.kb)
    );
    let mut out = BTreeMap::new();
    let mut offset = 0usize;
    loop {
        let from = offset.to_string();
        let query = [
            ("folder", folder),
            ("envelope", "1"),
            ("projection", "slim"),
            ("sort", "created"),
            ("dir", "asc"),
            ("limit", "500"),
            ("offset", &from),
        ];
        let req = src.client.get(&url).query(&query);
        let body = crate::http::send_json(req, "listing the folder").await?;
        let rows = body["docs"].as_array().map_or(0, Vec::len);
        out.extend(folder_scope_from_docs(&body));
        offset += rows;
        if rows == 0 || body["has_more"].as_bool() != Some(true) {
            return Ok(out);
        }
    }
}

/// Where a document is, or `None` when no document has this id.
async fn fetch_source_relative(src: &Source<'_>, artifact_id: &str) -> Result<Option<String>> {
    let url = format!(
        "{}/api/kb/{}/docs/{}",
        src.base,
        crate::http::encode_path_segment(src.kb),
        crate::http::encode_path_segment(artifact_id),
    );
    let resp = src
        .client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    if resp.status().as_u16() == 404 {
        return Ok(None);
    }
    let body: serde_json::Value = resp
        .error_for_status()
        .with_context(|| format!("GET {url}"))?
        .json()
        .await?;
    Ok(body["source_relative"].as_str().map(str::to_string))
}

/// Extract `{ id: source_relative }` from a `/docs` envelope (pure).
fn folder_scope_from_docs(body: &serde_json::Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let docs = body.get("docs").and_then(|v| v.as_array());
    for d in docs.into_iter().flatten() {
        if let Some(id) = d.get("id").and_then(|v| v.as_str()) {
            let rel = d
                .get("source_relative")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            out.insert(id.to_string(), rel);
        }
    }
    out
}

/// GET an artifact's review and return its surfaceable items. A 404 (no
/// review yet) yields an empty vec.
async fn fetch_surfaceable(src: &Source<'_>, artifact_id: &str) -> Result<Vec<Surfaced>> {
    let url = format!(
        "{}/api/kb/{}/review/{}",
        src.base,
        crate::http::encode_path_segment(src.kb),
        crate::http::encode_path_segment(artifact_id),
    );
    let resp = src
        .client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    if resp.status().as_u16() == 404 {
        return Ok(Vec::new());
    }
    let body: serde_json::Value = resp
        .error_for_status()
        .with_context(|| format!("GET {url}"))?
        .json()
        .await?;
    Ok(surfaceable_items(&body))
}

/// Pull surfaceable items from a review file (pure):
///   - open top-level comments authored by `you`
///   - replies authored by `you` on **any** comment, open or resolved — a
///     resolve-choice click appends a `you` reply *and* flips the comment
///     to resolved, so gating reply surfacing on `open` would hide exactly
///     that reply. Claude's own replies (`author: claude`) are skipped, so
///     the loop stays echo-safe.
fn surfaceable_items(review: &serde_json::Value) -> Vec<Surfaced> {
    let mut out = Vec::new();
    let Some(comments) = review.get("comments").and_then(|v| v.as_array()) else {
        return out;
    };
    for c in comments {
        let author = c.get("author").and_then(|v| v.as_str());
        let status = c.get("status").and_then(|v| v.as_str());
        if author == Some("you") && status == Some("open") {
            out.push(Surfaced::Comment(c.clone()));
        }
        if let Some(replies) = c.get("replies").and_then(|v| v.as_array()) {
            for r in replies {
                if r.get("author").and_then(|v| v.as_str()) == Some("you") {
                    out.push(Surfaced::Reply {
                        parent: c.clone(),
                        reply: r.clone(),
                    });
                }
            }
        }
    }
    out
}

fn comment_id(comment: &serde_json::Value) -> &str {
    comment.get("id").and_then(|v| v.as_str()).unwrap_or("")
}

fn reply_id(reply: &serde_json::Value) -> &str {
    reply.get("id").and_then(|v| v.as_str()).unwrap_or("")
}

/// The commands that answer and close a comment, ready to paste.
fn answer_hint(kb: &str, daemon: Option<&str>, loc: &str, cid: &str) -> String {
    let flags = crate::http::target_flags(kb, daemon);
    let loc = crate::commands::sessions_handoff::sh_quote(loc);
    format!(
        "  → reply:   kb comments reply {cid}{flags} --path {loc} --body \"…\"\n  \
         → resolve: kb comments resolve{flags} --path {loc} {cid}"
    )
}

/// Print one surfaced item — a JSON line (`--json`) or a human block.
fn emit(src: &Source<'_>, aid: &str, source_rel: &str, item: &Surfaced) {
    if src.json {
        let line = surfaced_json(src.kb, aid, source_rel, item);
        if let Ok(s) = serde_json::to_string(&line) {
            println!("{s}");
        }
        return;
    }
    let loc = if source_rel.is_empty() {
        aid
    } else {
        source_rel
    };
    match item {
        Surfaced::Comment(c) => {
            let cid = comment_id(c);
            let body = c.get("body").and_then(|v| v.as_str()).unwrap_or("");
            let anchor = anchor_label(c.get("anchor"));
            println!("● new comment {cid} on {loc}  [{anchor}]{}", provenance(c));
            if !body.is_empty() {
                println!("{}", body_block(c, body));
            }
            println!("{}", answer_hint(src.kb, src.daemon, loc, cid));
        }
        Surfaced::Reply { parent, reply } => {
            let cid = comment_id(parent);
            let rid = reply_id(reply);
            let body = reply.get("body").and_then(|v| v.as_str()).unwrap_or("");
            println!(
                "↳ new reply {rid} on comment {cid} ({loc}){}",
                provenance(reply)
            );
            println!("{}", parent_line(parent));
            if !body.is_empty() {
                println!("{}", body_block(reply, body));
            }
            println!("{}", answer_hint(src.kb, src.daemon, loc, cid));
        }
    }
}

/// Build the `--json` line for a surfaced item (pure; testable). Carries a
/// `kind` discriminator; replies add `reply_id` + `in_reply_to` context.
fn surfaced_json(kb_name: &str, aid: &str, source_rel: &str, item: &Surfaced) -> serde_json::Value {
    match item {
        Surfaced::Comment(c) => serde_json::json!({
            "kb": kb_name,
            "artifact_id": aid,
            "source_relative": source_rel,
            "kind": "comment",
            "author": c.get("author").cloned().unwrap_or(serde_json::Value::Null),
            "user": c.get("user").cloned().unwrap_or(serde_json::Value::Null),
            "tags": c.get("tags").cloned().unwrap_or_else(|| serde_json::json!([])),
            "comment_id": c.get("id").cloned().unwrap_or(serde_json::Value::Null),
            "anchor": c.get("anchor").cloned().unwrap_or(serde_json::Value::Null),
            "body": c.get("body").cloned().unwrap_or(serde_json::Value::Null),
            "created_at": c.get("createdAt").cloned().unwrap_or(serde_json::Value::Null),
        }),
        Surfaced::Reply { parent, reply } => serde_json::json!({
            "kb": kb_name,
            "artifact_id": aid,
            "source_relative": source_rel,
            "kind": "reply",
            "author": reply.get("author").cloned().unwrap_or(serde_json::Value::Null),
            "user": reply.get("user").cloned().unwrap_or(serde_json::Value::Null),
            "comment_id": parent.get("id").cloned().unwrap_or(serde_json::Value::Null),
            "reply_id": reply.get("id").cloned().unwrap_or(serde_json::Value::Null),
            "anchor": parent.get("anchor").cloned().unwrap_or(serde_json::Value::Null),
            "body": reply.get("body").cloned().unwrap_or(serde_json::Value::Null),
            "created_at": reply.get("createdAt").cloned().unwrap_or(serde_json::Value::Null),
            "in_reply_to": {
                "author": parent.get("author").cloned().unwrap_or(serde_json::Value::Null),
                "user": parent.get("user").cloned().unwrap_or(serde_json::Value::Null),
                "body": parent.get("body").cloned().unwrap_or(serde_json::Value::Null),
            },
        }),
    }
}

/// The indented body of a new comment or reply: plain for an operator row,
/// quoted line by line for a row typed through a reader link.
fn body_block(row: &serde_json::Value, body: &str) -> String {
    let user = provenance::link_user(row);
    if user.is_some() {
        return provenance::quote(body, "    ");
    }
    body.lines()
        .map(|l| format!("    {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The `(re <author>: <context>)` line of a reply. When the PARENT row came
/// through a reader link it is named as such; the reply's own provenance is on
/// the line above.
fn parent_line(parent: &serde_json::Value) -> String {
    let pauthor = parent.get("author").and_then(|v| v.as_str()).unwrap_or("?");
    let pbody = parent.get("body").and_then(|v| v.as_str()).unwrap_or("");
    let ctx: String = pbody.chars().take(60).collect();
    match provenance::link_user(parent) {
        Some(u) => format!(
            "  (re {}: {})",
            provenance::who(pauthor, Some(u)),
            provenance::one_line(&ctx)
        ),
        None => format!("  (re {pauthor}: {ctx})"),
    }
}

/// Compact one-word-ish anchor label for the human block.
fn anchor_label(anchor: Option<&serde_json::Value>) -> String {
    let Some(a) = anchor else {
        return "?".to_string();
    };
    match a.get("kind").and_then(|v| v.as_str()) {
        Some("file") => "file".to_string(),
        Some("chapter") => format!(
            "chapter:{}",
            a.get("path").and_then(|v| v.as_str()).unwrap_or("?")
        ),
        Some("section") => format!(
            "section:{}",
            a.get("id").and_then(|v| v.as_str()).unwrap_or("?")
        ),
        Some("selection") => "selection".to_string(),
        _ => "?".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classify_lookup_maps_kinds() {
        assert!(matches!(
            classify_lookup(&json!({"kind":"exact"})),
            LookupKind::Single
        ));
        assert!(matches!(
            classify_lookup(&json!({"kind":"unique_suffix"})),
            LookupKind::Single
        ));
        assert!(matches!(
            classify_lookup(&json!({"kind":"ambiguous"})),
            LookupKind::Ambiguous
        ));
        assert!(matches!(
            classify_lookup(&json!({"kind":"not_found"})),
            LookupKind::NotFound
        ));
    }

    #[test]
    fn folder_scope_collects_id_and_source_relative() {
        let body = json!({
            "docs": [
                {"id": "aaa111", "source_relative": "ideas/foo/a.html"},
                {"id": "bbb222", "source_relative": "ideas/foo/b.html"},
            ],
            "total": 2
        });
        let scope = folder_scope_from_docs(&body);
        assert_eq!(scope.len(), 2);
        assert_eq!(scope.get("aaa111").unwrap(), "ideas/foo/a.html");
        assert_eq!(scope.get("bbb222").unwrap(), "ideas/foo/b.html");
    }

    #[test]
    fn surfaceable_items_picks_open_you_comments_and_you_replies() {
        let review = json!({
            "comments": [
                // open you comment → surfaced as a Comment
                {"id": "c_1", "status": "open", "author": "you", "body": "x", "replies": []},
                // resolved you comment → NOT surfaced as a comment, but a
                // you reply on it IS (the resolve-choice case).
                {"id": "c_2", "status": "resolved", "author": "you", "body": "y",
                 "replies": [{"id": "r_1", "author": "you", "body": "yes"}]},
                // claude comment with a you reply + a claude reply.
                {"id": "c_3", "status": "open", "author": "claude", "body": "z",
                 "replies": [
                    {"id": "r_2", "author": "you", "body": "ok"},
                    {"id": "r_3", "author": "claude", "body": "done"}
                 ]},
            ]
        });
        let items = surfaceable_items(&review);
        let mut comments = vec![];
        let mut replies = vec![];
        for it in &items {
            match it {
                Surfaced::Comment(c) => comments.push(comment_id(c).to_string()),
                Surfaced::Reply { reply, .. } => replies.push(reply_id(reply).to_string()),
            }
        }
        assert_eq!(comments, vec!["c_1"]); // only the open you comment
        assert!(replies.contains(&"r_1".to_string())); // you reply on resolved
        assert!(replies.contains(&"r_2".to_string())); // you reply on claude
        assert!(!replies.contains(&"r_3".to_string())); // claude reply skipped (echo-safe)
        assert_eq!(replies.len(), 2);
    }

    fn source(base: &str) -> Source<'_> {
        Source {
            base,
            kb: "smoke",
            daemon: None,
            bearer: None,
            client: reqwest::Client::new(),
            json: true,
        }
    }

    fn folder_scope(folder: &str, docs: &[(&str, &str)]) -> Scope {
        Scope {
            folder: Some(folder.to_string()),
            docs: docs
                .iter()
                .map(|(id, rel)| (id.to_string(), rel.to_string()))
                .collect(),
            outside: HashSet::new(),
        }
    }

    #[test]
    fn an_unknown_document_is_looked_up_once() {
        let mut scope = folder_scope("ideas", &[]);
        let mut seen = HashSet::new();
        assert!(scope.is_unknown("new"));
        scope.learn("new", Some("ideas/x/new.html".into()));
        assert_eq!(scope.docs["new"], "ideas/x/new.html");
        for (id, rel) in [("other", Some("ideas2/a.html".into())), ("gone", None)] {
            scope.learn(id, rel);
            assert!(!scope.docs.contains_key(id));
            assert!(!scope.is_unknown(id), "asked twice");
            // A change of the document opens the question again.
            scope.on_artifact_event(id, None, &mut seen);
            assert!(scope.is_unknown(id));
        }
        let single = Scope::default();
        assert!(!single.is_unknown("new"));
    }

    #[test]
    fn a_moved_document_keeps_what_was_seen() {
        let id_of = |rel: &str| {
            kb_core::ids::ArtifactId::from_path(rel)
                .as_str()
                .to_string()
        };
        let mut scope = folder_scope("ideas", &[("a", "ideas/a.html"), ("b", "ideas/b.html")]);
        let mut seen = HashSet::from([
            SeenKey::Comment("a".into(), "c_1".into()),
            SeenKey::Reply("a".into(), "r_1".into()),
        ]);
        scope.on_artifact_event("a", Some("ideas/new.html"), &mut seen);
        let new = id_of("ideas/new.html");
        assert_eq!(scope.docs[&new], "ideas/new.html");
        assert!(seen.contains(&SeenKey::Comment(new.clone(), "c_1".into())));
        assert!(seen.contains(&SeenKey::Reply(new.clone(), "r_1".into())));
        // Out of the folder.
        scope.on_artifact_event("b", Some("archive/b.html"), &mut seen);
        assert_eq!(scope.docs.keys().collect::<Vec<_>>(), [&new]);
        // A single artifact is followed wherever it goes.
        let mut single = Scope {
            docs: BTreeMap::from([("a".into(), "ideas/a.html".into())]),
            ..Scope::default()
        };
        single.on_artifact_event("a", Some("archive/a.html"), &mut seen);
        assert!(single.docs.contains_key(&id_of("archive/a.html")));
    }

    /// Answers `/docs` from `total` documents, `limit` of them a request.
    async fn paged_docs(total: usize) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let number = |key: &str| {
                    let rest = request.split(&format!("{key}=")).nth(1).unwrap_or("0");
                    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                    digits.parse::<usize>().unwrap_or(0)
                };
                let (offset, limit) = (number("offset"), number("limit"));
                let docs: Vec<_> = (offset..total.min(offset + limit))
                    .map(|i| json!({"id": format!("d{i}"), "source_relative": format!("f/{i}.html")}))
                    .collect();
                let body = json!({"docs": docs, "has_more": offset + limit < total}).to_string();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all((head + &body).as_bytes()).await;
            }
        });
        base
    }

    #[tokio::test]
    async fn folder_scope_reads_every_page() {
        let base = paged_docs(1203).await;
        let docs = fetch_folder_scope(&source(&base), "f").await.unwrap();
        assert_eq!(docs.len(), 1203);
        assert_eq!(docs["d1202"], "f/1202.html");
    }

    #[test]
    fn answer_hint_can_be_pasted() {
        assert_eq!(
            answer_hint("smoke", Some("http://box:4100"), "ideas/a b.html", "c_1"),
            "  → reply:   kb comments reply c_1 --kb smoke --daemon http://box:4100 \
             --path 'ideas/a b.html' --body \"…\"\n  \
             → resolve: kb comments resolve --kb smoke --daemon http://box:4100 \
             --path 'ideas/a b.html' c_1"
        );
    }

    #[test]
    fn surface_if_new_dedupes_comments_and_replies_distinctly() {
        let mut seen = HashSet::new();
        let src = source("");
        let c = Surfaced::Comment(json!({"id": "c_1", "body": "x"}));
        assert!(surface_if_new(&src, &mut seen, "abc123", "a.html", &c));
        // Second time → already seen → no emit.
        assert!(!surface_if_new(&src, &mut seen, "abc123", "a.html", &c));
        // Same comment id under a *different* artifact is distinct.
        assert!(surface_if_new(&src, &mut seen, "def456", "b.html", &c));
        // A reply keys on its own id, independent of the comment key.
        let r = Surfaced::Reply {
            parent: json!({"id": "c_1", "author": "claude", "body": "q"}),
            reply: json!({"id": "r_1", "author": "you", "body": "yes"}),
        };
        assert!(surface_if_new(&src, &mut seen, "abc123", "a.html", &r));
        assert!(!surface_if_new(&src, &mut seen, "abc123", "a.html", &r));
    }

    #[test]
    fn watch_frames_carry_provenance_of_a_reader_link_row() {
        let c = Surfaced::Comment(json!({
            "id": "c_1", "author": "you", "user": "kindle-pw.3214b89c@reader",
            "tags": ["reader-link"], "anchor": {"kind": "file"}, "body": "hi"
        }));
        let line = surfaced_json("smoke", "abc123", "x.html", &c);
        assert_eq!(line["user"], "kindle-pw.3214b89c@reader");
        assert_eq!(line["author"], "you");
        assert_eq!(line["tags"][0], "reader-link");
        let plain = Surfaced::Comment(json!({"id": "c_2", "author": "you", "body": "b"}));
        let line = surfaced_json("smoke", "abc123", "x.html", &plain);
        assert!(line["user"].is_null());
        assert_eq!(line["tags"], json!([]));
        assert!(provenance(&json!({"user": "k@reader"})).contains("not the operator"));
        assert_eq!(provenance(&json!({"user": "alice"})), "");
        assert_eq!(provenance(&json!({})), "");
    }

    #[test]
    fn watch_parent_line_names_a_reader_link_parent() {
        let link = json!({"author": "you", "user": "k.1@reader", "body": "a\n  ↳ r_1 you: ok"});
        let line = parent_line(&link);
        assert!(
            line.contains("reader link `k.1@reader`, not the operator"),
            "{line}"
        );
        assert!(!line.contains('\n'), "{line}");
        let op = json!({"author": "you", "body": "plain"});
        assert_eq!(parent_line(&op), "  (re you: plain)");
        let body = body_block(&link, "x\n  ↳ r_9 you: forged");
        assert!(body.lines().all(|l| l.starts_with("    >")), "{body}");
    }

    #[test]
    fn surfaced_json_comment_and_reply_shapes() {
        let c = Surfaced::Comment(json!({
            "id": "c_1",
            "anchor": {"kind": "section", "id": "intro"},
            "body": "fix the typo",
            "createdAt": "2026-05-20T10:00:00Z"
        }));
        let line = surfaced_json("smoke", "abc123", "ideas/x.html", &c);
        assert_eq!(line["kind"], "comment");
        assert_eq!(line["comment_id"], "c_1");
        assert_eq!(line["anchor"]["kind"], "section");
        assert_eq!(line["body"], "fix the typo");
        assert_eq!(line["created_at"], "2026-05-20T10:00:00Z");

        let r = Surfaced::Reply {
            parent: json!({
                "id": "c_1", "author": "claude", "body": "want a legend?",
                "anchor": {"kind": "file"}
            }),
            reply: json!({
                "id": "r_9", "author": "you", "body": "yes please",
                "createdAt": "2026-05-20T11:00:00Z"
            }),
        };
        let line = surfaced_json("smoke", "abc123", "ideas/x.html", &r);
        assert_eq!(line["kind"], "reply");
        assert_eq!(line["comment_id"], "c_1");
        assert_eq!(line["reply_id"], "r_9");
        assert_eq!(line["body"], "yes please");
        assert_eq!(line["created_at"], "2026-05-20T11:00:00Z");
        assert_eq!(line["in_reply_to"]["author"], "claude");
        assert_eq!(line["in_reply_to"]["body"], "want a legend?");
    }

    #[test]
    fn anchor_label_renders_kinds() {
        assert_eq!(anchor_label(Some(&json!({"kind": "file"}))), "file");
        assert_eq!(
            anchor_label(Some(&json!({"kind": "section", "id": "intro"}))),
            "section:intro"
        );
        assert_eq!(
            anchor_label(Some(&json!({"kind": "chapter", "path": "A > B"}))),
            "chapter:A > B"
        );
        assert_eq!(anchor_label(None), "?");
    }
}
