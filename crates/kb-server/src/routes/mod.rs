//! HTTP route handlers — topic 11 §B endpoints.

use std::path::Path;

/// `NotFound` when no document of the kb has this id.
pub(crate) async fn require_doc(
    ctx: &crate::state::KbContext,
    kb: &str,
    id: &str,
) -> kb_core::Result<()> {
    match ctx.storage.get_by_id(id.to_string()).await? {
        Some(_) => Ok(()),
        None => Err(kb_core::Error::NotFound(format!(
            "no artifact {id} in kb {kb}"
        ))),
    }
}

/// Resolve the `{kb}` path segment to its [`KbContext`], or the problem+json
/// response to return on a malformed name (400) or unknown kb (404). D2 —
/// centralises the `KbName::new` + `kbs.get` preamble that was copy-pasted
/// across ~50 handlers (and had begun to drift). Returns the parsed `KbName`
/// too so handlers that log / format it don't re-parse. Usage:
/// `let (kb_name, ctx) = match resolve_kb(&state, &kb) { Ok(v) => v, Err(r) => return r };`
///
/// The `Err` variant is a fully-built `Response` (rather than a `kb_core::Error`)
/// so handlers can `return` it directly; that response is large, but the error
/// path is the rare malformed-name / unknown-kb case, so the
/// `result_large_err` cost is accepted over boxing it at every call site.
#[allow(clippy::result_large_err)]
pub(crate) fn resolve_kb<'a>(
    state: &'a crate::state::KbHandles,
    kb: &str,
) -> Result<
    (kb_core::types::KbName, &'a crate::state::KbContext),
    axum::response::Response<axum::body::Body>,
> {
    let kb_name = kb_core::types::KbName::new(kb)
        .map_err(|e| crate::middleware::error_to_problem_json(&e))?;
    match state.kbs.get(&kb_name) {
        Some(ctx) => Ok((kb_name, ctx)),
        None => Err(crate::middleware::error_to_problem_json(
            &kb_core::Error::NotFound(format!("kb {kb_name}")),
        )),
    }
}

/// Reject artifact ids that could traverse out of per-kb state dirs
/// (`.review/<id>.json`, attachment dirs) or inject FS metacharacters.
/// `kb_core::ids::ArtifactId` is hex (12 chars) but these API surfaces
/// accept any caller-provided id; allow alphanumerics + dash +
/// underscore + dot, reject `..` and leading/trailing dots. Shared by
/// the review, comments, attachments and history routes — `versions`
/// keeps its own STRICTER `is_hex_artifact_id` (exactly the 12-hex SHA
/// prefix), so don't "unify" that one into this.
pub(crate) fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !id.starts_with('.')
        && !id.ends_with('.')
}

/// Map a file extension to a static Content-Type. Shared by the SPA
/// ServeDir fallback (`spa`) and the artifact-subdomain server
/// (`artifact`) — one function so the two can't drift (they did: the
/// artifact copy was missing `mjs`/`ico`/`map`/`txt` and served them
/// as `application/octet-stream`).
pub(crate) fn guess_content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("map") => "application/json",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Run per-corpus futures with bounded concurrency (≤ `cap` in flight),
/// collecting results in **submission order** (the order of `futs`).
///
/// Every federated ("scope=all" / fleet) read handler has the same shape: one
/// async call per corpus, results merged. Done serially the latency grows
/// linearly with corpus count. `buffered_join` runs up to `cap` of those
/// futures concurrently and yields their results in submission order — built on
/// `buffered`, NOT `buffer_unordered`, because the merge is order-sensitive:
/// RRF arm order, first-wins merge maps, and relevance-mode output all depend on
/// deterministic submission order (invariants 10/11). A completion-order collect
/// would silently flip them under load.
///
/// Callers build one boxed future per corpus (capturing `&ctx` plus any shared
/// borrows under a single lifetime — so no higher-ranked closure is needed) and
/// bake the kb name into each future's output so it travels with the result.
/// Each future returns its corpus's partial; the caller folds and DROPS failures,
/// preserving the per-corpus skip-on-error isolation every handler already has —
/// a future must NEVER `?`-propagate a per-corpus error (that would 500 the whole
/// fleet view).
///
/// Invariant 15: inside each future, take any `std::sync::Mutex` guard, extract
/// the owned value, and DROP the guard before the first `.await`.
pub(crate) async fn buffered_join<'f, T: Send + 'f>(
    futs: Vec<std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'f>>>,
    cap: usize,
) -> Vec<T> {
    use futures::stream::StreamExt;
    futures::stream::iter(futs)
        .buffered(cap.max(1))
        .collect()
        .await
}

/// Default concurrency cap for [`buffered_join`]: at most this many corpora
/// are queried at once, bounding the `spawn_blocking` pool + embedder IPC
/// pressure and keeping the daemon a fair neighbour when several share one
/// host. PF-R1 — this literal is now also the **default** of the operator-
/// configurable `[server] fanout_cap` (`crate::state::KbHandles::fanout_cap`,
/// resolved at boot/restart, see docs/configuration.md), so an unconfigured
/// daemon is byte-identical either way. Every federated `buffered_join` call
/// site across every file under `routes/` — INCLUDING `routes/sessions.rs`
/// (migrated last, ~48 call sites) — now reads `state.fanout_cap` instead of
/// this constant directly; the PF-R1 migration is complete, with no pending
/// exceptions. This constant remains the one true default value + the
/// literal `KbHandles::new()` seeds `fanout_cap` from before the real
/// config loads — never let it drift from `ServerSection::default_fanout_cap()`.
pub(crate) const FANOUT_CAP: usize = 8;

/// One boxed per-corpus future for [`buffered_join`], borrowing for `'a`. Saves
/// each federated handler from spelling out the `Pin<Box<dyn Future …>>` (which
/// trips `clippy::type_complexity`).
pub(crate) type CorpusFut<'a, T> =
    std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The most a search request's body may weigh.
const MAX_ASK_BYTES: usize = 8 * 1024;
/// The longest text that is looked for, in characters.
pub(crate) const MAX_ASK_CHARS: usize = 500;

/// The body of a search that carries its words in the body, because a proxy
/// writes whole addresses to its log: `sessions/find`, `slates-search`,
/// `lookup`, `sessions/other-end`. `fields` names what may be asked. The refusal never repeats what
/// was sent, as serde's own message would.
#[allow(clippy::result_large_err)]
pub(crate) fn read_ask<T: serde::de::DeserializeOwned>(
    body: &[u8],
    fields: &str,
) -> Result<T, axum::response::Response<axum::body::Body>> {
    if body.len() > MAX_ASK_BYTES {
        return Err(terms::payload_too_large("request body over 8 KiB"));
    }
    serde_json::from_slice(body)
        .map_err(|_| refuse_ask(format!("the body must be JSON with these fields: {fields}")))
}

/// 400 for a search that cannot be answered as it was asked.
pub(crate) fn refuse_ask(why: impl Into<String>) -> axum::response::Response<axum::body::Body> {
    terms::no_store(crate::middleware::error_to_problem_json(
        &kb_core::Error::BadRequest(why.into()),
    ))
}

/// The text of a search as one line, at most `max` characters long.
#[allow(clippy::result_large_err)]
pub(crate) fn ask_text(
    text: &str,
    max: usize,
) -> Result<String, axum::response::Response<axum::body::Body>> {
    // `one_line` drops these two, which would join the words around them.
    let text = text.replace(['\u{2028}', '\u{2029}'], " ");
    let line = kb_core::invisible::one_line(&text);
    let line = line.trim();
    if line.is_empty() || line.chars().count() > max {
        return Err(refuse_ask(format!("text must be 1 to {max} characters")));
    }
    Ok(line.to_string())
}

/// The choices that a search in conversations and one on boards share.
#[allow(clippy::result_large_err)]
pub(crate) fn check_ask(
    since_unix: Option<i64>,
    until_unix: Option<i64>,
    tool: Option<&str>,
    limit: Option<u32>,
) -> Result<(), axum::response::Response<axum::body::Body>> {
    if let (Some(since), Some(until)) = (since_unix, until_unix) {
        if since >= until {
            return Err(refuse_ask("since_unix must be before until_unix"));
        }
    }
    let known = kb_core::sessions::HARNESSES;
    if tool.is_some_and(|t| !known.contains(&t)) {
        let known = known.join(", ");
        return Err(refuse_ask(format!("unknown tool; one of: {known}")));
    }
    if limit.is_some_and(|n| !(1..=50).contains(&n)) {
        return Err(refuse_ask("limit must be 1 to 50"));
    }
    Ok(())
}

pub mod anchors;
pub mod artifact;
pub mod artifacts;
pub mod atlas;
pub mod atlas_field;
pub mod attachments;
pub mod boards;
pub(crate) mod boundary;
pub mod capture;
pub mod changes;
pub mod client_errors;
pub mod coderefs;
pub mod comments;
pub mod compact;
pub mod config;
pub mod context;
pub mod daycard;
pub mod desk;
pub mod dispatch;
pub mod dispatch_api;
pub mod dispatch_ask;
pub mod dispatch_claim;
pub mod dispatch_keys;
pub mod dispatch_ops;
pub mod dispatch_perm;
pub mod dispatch_question;
pub mod dispatch_resume;
pub mod dispatch_rules;
pub mod dispatch_send;
pub mod dispatch_start;
pub mod docs;
pub mod docs_asof;
pub mod download;
pub mod drop;
pub mod ebook;
pub mod ebooks;
pub mod echoes;
pub mod errors;
pub mod events;
pub mod exclusions;
pub mod facets;
pub mod folders;
pub mod graph;
pub mod guest;
pub mod guest_api;
pub mod guest_gate;
pub mod health;
pub mod history;
pub mod identity;
pub mod inbox;
pub mod kbs;
pub mod links;
pub mod lists;
pub mod log_level;
pub mod lookup;
pub mod lookup_all;
pub mod memory;
pub mod memory_links;
pub mod metrics;
pub mod notes;
pub(crate) mod past_names;
pub(crate) mod past_text;
pub mod project_corpora;
pub mod prompt;
pub mod proposals;
pub mod quarantine;
pub mod reader;
pub mod reader_comments;
pub mod reader_keep;
pub mod reader_render;
pub mod reindex;
pub mod relocate;
pub mod resurface;
pub mod review;
pub mod review_notes;
pub mod saved_queries;
pub mod schema;
pub mod search;
pub(crate) mod search_place;
pub(crate) mod search_project;
pub mod search_words;
pub mod session_brief;
pub mod session_card;
pub mod session_documents;
pub mod session_handoff;
pub(crate) mod session_left;
pub mod session_other_end;
pub mod session_ways_at;
pub mod sessions;
pub mod sessions_chain_view;
pub mod sessions_find;
pub mod sessions_lean;
pub mod settings;
pub mod share;
pub mod shutdown;
pub mod since_visit;
pub mod slates;
pub mod slates_search;
pub mod slo;
pub mod sources;
pub mod spa;
pub mod stats;
pub mod tags;
pub mod terms;
pub mod terms_move;
pub mod terms_pause;
pub mod timeline;
pub mod turn;
pub mod users;
pub mod versions;

#[cfg(test)]
mod tests {
    use super::is_safe_id;

    #[test]
    fn is_safe_id_accepts_hex_and_slugs() {
        assert!(is_safe_id("f5919686f042"));
        assert!(is_safe_id("kitchen-sink"));
        assert!(is_safe_id("multi_page-01"));
    }

    #[test]
    fn is_safe_id_rejects_traversal() {
        assert!(!is_safe_id(".."));
        assert!(!is_safe_id("../escape"));
        assert!(!is_safe_id("a/b"));
        assert!(!is_safe_id(""));
        assert!(!is_safe_id(".hidden"));
        assert!(!is_safe_id("trailing."));
        assert!(!is_safe_id("foo..bar"));
    }

    #[test]
    fn guess_content_type_covers_pwa_manifest_and_icons() {
        use super::guess_content_type;
        use std::path::Path;
        // The PWA manifest must be served as application/manifest+json, NOT the
        // octet-stream fallback — the SPA handler (spa.rs) sets Content-Type
        // from this map, so a missing arm silently breaks PWA install.
        assert_eq!(
            guess_content_type(Path::new("manifest.webmanifest")),
            "application/manifest+json"
        );
        assert_eq!(guess_content_type(Path::new("icon-512.png")), "image/png");
        assert_eq!(
            guess_content_type(Path::new("logomark.svg")),
            "image/svg+xml"
        );
    }

    use super::{ask_text, check_ask, read_ask};

    #[test]
    fn a_search_text_is_one_line_within_its_limit() {
        let ok = |t: &str| ask_text(t, 5).ok();
        assert_eq!(ok("  a\n\tb "), Some("a b".to_string()));
        assert_eq!(ok("a\u{2028}b"), Some("a b".to_string()));
        // Characters, not bytes.
        assert_eq!(ok("ééééé"), Some("ééééé".to_string()));
        assert_eq!(ok("abcdef"), None);
        for nothing in ["", " \n ", "\u{200b}"] {
            assert_eq!(ok(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn a_search_choice_that_means_nothing_is_refused() {
        let ok = |since, until, tool, limit| check_ask(since, until, tool, limit).is_ok();
        assert!(ok(None, None, None, None));
        assert!(ok(Some(1), Some(2), Some("claude"), Some(50)));
        assert!(!ok(Some(2), Some(2), None, None));
        assert!(!ok(None, None, Some("Claude Code"), None));
        assert!(!ok(None, None, Some(""), None));
        assert!(!ok(None, None, None, Some(0)));
        assert!(!ok(None, None, None, Some(51)));
    }

    #[tokio::test]
    async fn a_refused_search_does_not_repeat_what_was_asked() {
        let body = br#"{"text": ["my words"]}"#;
        let refused = read_ask::<std::collections::HashMap<String, String>>(body, "text");
        let refused = refused.expect_err("a list is no text");
        assert_eq!(refused.status(), 400);
        assert_eq!(refused.headers()["cache-control"], "no-store");
        let said = axum::body::to_bytes(refused.into_body(), 4096).await;
        let said = String::from_utf8(said.unwrap().to_vec()).unwrap();
        assert!(said.contains("these fields: text"), "{said}");
        assert!(!said.contains("my words"), "{said}");
        let heavy = vec![b' '; 8 * 1024 + 1];
        let refused = read_ask::<String>(&heavy, "text").expect_err("too heavy");
        assert_eq!(refused.status(), 413);
    }

    use super::buffered_join;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    type BoxFut<T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>;

    // invariant:28 submission-order
    #[tokio::test]
    async fn buffered_join_preserves_submission_order_not_completion_order() {
        // Earlier futures sleep LONGER, so completion order is the reverse of
        // submission order. `buffered` must still yield in submission order —
        // this is the determinism property the whole milestone rests on.
        let mut futs: Vec<BoxFut<u8>> = Vec::new();
        for k in 0u8..6 {
            let ms = (6 - k as u64) * 5;
            futs.push(Box::pin(async move {
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                k
            }));
        }
        let out = buffered_join(futs, 8).await;
        assert_eq!(out, vec![0, 1, 2, 3, 4, 5]);
    }

    #[tokio::test]
    async fn buffered_join_caps_concurrency() {
        // cap=3, N=6 → exactly two full barrier cycles of 3. A Barrier of size
        // `cap` only releases when `cap` futures are simultaneously in flight,
        // proving `buffered` runs `cap` concurrently; the timeout converts an
        // under-parallelised (would-deadlock) failure into a clean assertion.
        const CAP: usize = 3;
        let inflight = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(tokio::sync::Barrier::new(CAP));
        let mut futs: Vec<BoxFut<()>> = Vec::new();
        for _ in 0..(CAP * 2) {
            let inflight = inflight.clone();
            let max_seen = max_seen.clone();
            let barrier = barrier.clone();
            futs.push(Box::pin(async move {
                let cur = inflight.fetch_add(1, Ordering::SeqCst) + 1;
                max_seen.fetch_max(cur, Ordering::SeqCst);
                barrier.wait().await;
                inflight.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        let res =
            tokio::time::timeout(std::time::Duration::from_secs(5), buffered_join(futs, CAP)).await;
        assert!(
            res.is_ok(),
            "buffered_join did not reach cap concurrency within timeout"
        );
        assert_eq!(
            max_seen.load(Ordering::SeqCst),
            CAP,
            "concurrency should reach exactly the cap"
        );
    }

    // invariant:28 fold-drop-isolation
    #[tokio::test]
    async fn buffered_join_fold_drops_failing_corpora() {
        // Each future returns (k, Result); the CALLER folds Ok and drops Err —
        // the per-corpus skip-on-error isolation every handler relies on.
        let mut futs: Vec<BoxFut<(u8, Result<u8, &'static str>)>> = Vec::new();
        for (k, ok) in [(0u8, true), (1, false), (2, true)] {
            futs.push(Box::pin(async move {
                (k, if ok { Ok(k) } else { Err("boom") })
            }));
        }
        let out = buffered_join(futs, 8).await;
        let survivors: Vec<u8> = out.into_iter().filter_map(|(_, r)| r.ok()).collect();
        assert_eq!(survivors, vec![0, 2]); // corpus 1 dropped; 0 and 2 survive, in order
    }
}
