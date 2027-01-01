//! Top-level router. Two trees nested under one Router: the `/api/*` tree
//! for the parent origin's REST + SSE surface, and the artifact-subdomain
//! fallback that serves `<id>.artifacts.localhost:4000` requests.
//!
//! Unmatched `/api/*` is a 404 problem+json on the nest (`api_not_found`),
//! not the SPA fallback. `GET /metrics` is Prometheus text of the same
//! counters as `GET /api/metrics` (JSON). Anything else that misses an
//! explicit route hits [`routes::dispatch::fallback`], which branches on
//! `Host:` (artifact subdomain → artifact serve, otherwise the SPA shell).

use crate::middleware::{
    auth_bearer, count_requests, guest_boundary, host_guard, is_loopback_web_origin,
    origin_allowlist, rate_limit, RateLimiter,
};
use crate::routes;
use crate::state::KbHandles;
use crate::terminal;
use axum::{
    extract::DefaultBodyLimit,
    http::Method,
    middleware::from_fn_with_state,
    routing::{delete, get, patch, post, put},
    Router,
};
use std::sync::Arc;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;

/// The router, wrapped in the guest Host divert.
///
/// The divert is the OUTERMOST wrapper, outside every route:
/// `Router::layer` wraps each `MethodRouter`, and axum stamps `Allow` on a
/// 405 AFTER that layer ran, so a layer inside the router would leak
/// `allow: get,head` on a wrong-method request to the guest Host. As the
/// sole fallback of an outer router it runs before any routing.
pub fn build_router(state: Arc<KbHandles>) -> Router {
    Router::new()
        .fallback_service(operator_router(state.clone()))
        .layer(from_fn_with_state(state, guest_boundary))
}

fn operator_router(state: Arc<KbHandles>) -> Router {
    let auth_state = state.auth.clone();
    let origin_state = state.origin.clone();
    // v0.4 B1 + v0.5 Q1 — three per-token rate limiters, one per
    // endpoint family. Default 60 req/min/token; operators can dial
    // each independently via kb.toml `[server.rate_limit]`. Loopback
    // bypass is handled inside the middleware.
    let rate_limits = state.rate_limits;
    // v0.7.1 C1 — the limiters share the daemon's trusted-proxy Arc so
    // their loopback bypass evaluates the same set as `auth_bearer`.
    let trusted_proxies = state.origin.trusted_proxies.clone();
    let search_limiter = Arc::new(RateLimiter::new(
        rate_limits.search_per_min,
        std::time::Duration::from_secs(60),
        trusted_proxies.clone(),
    ));
    let atlas_limiter = Arc::new(RateLimiter::new(
        rate_limits.atlas_per_min,
        std::time::Duration::from_secs(60),
        trusted_proxies.clone(),
    ));
    let review_limiter = Arc::new(RateLimiter::new(
        rate_limits.review_per_min,
        std::time::Duration::from_secs(60),
        trusted_proxies.clone(),
    ));
    // M7: separate limiter for the history POST family
    // (open/scroll/search). Pre-M7 these routes were unrate-limited and
    // a runaway tab / buggy iframe runtime could fan out hundreds of
    // QPS into sqlite writes, monopolising the write lock. Default
    // 600/min/token (10/s) — well above legitimate use, low enough to
    // bound an adversarial client. Loopback bypass still applies.
    let history_limiter = Arc::new(RateLimiter::new(
        rate_limits.history_per_min,
        std::time::Duration::from_secs(60),
        trusted_proxies.clone(),
    ));
    // The page-count beacon gets its own bucket too; fixed cap, no config key.
    let page_count_limiter = Arc::new(RateLimiter::new(
        crate::usage_counts::PAGE_POSTS_PER_MIN,
        std::time::Duration::from_secs(60),
        trusted_proxies.clone(),
    ));
    // BPH-B2: the client-error beacon gets its own bucket (a crash loop must
    // not starve the history beacons); fixed cap, no config key.
    let client_errors_limiter = Arc::new(RateLimiter::new(
        crate::client_errors::POSTS_PER_MIN,
        std::time::Duration::from_secs(60),
        trusted_proxies,
    ));
    // Y-track — the attachment-upload body cap = the configured per-file
    // limit + multipart slack. `try_read` (uncontended at boot/restart)
    // falls back to the default if the lock is momentarily held. The
    // handler enforces the precise per-file size via a streaming abort;
    // this layer is the coarse outer backstop.
    let attachment_body_limit = state
        .config
        .try_read()
        .ok()
        .and_then(|c| c.server.attachments.as_ref().map(|a| a.max_file_bytes()))
        .unwrap_or(kb_core::attachments::DEFAULT_MAX_FILE_BYTES)
        .saturating_add(routes::attachments::BODY_LIMIT_SLACK)
        as usize;
    // U2 (v0.25 quick capture) — capture upload body cap. UNLIKE the
    // Y-track attachment_body_limit above, the capture endpoint accepts a
    // MULTI-FILE batch (`routes::capture::MAX_CAPTURE_FILES`), so a
    // single-file-sized limit (`max_file_bytes` + slack) starves a legal
    // multi-file request even when every individual file is under the
    // per-file cap (U2 follow-up finding: two 6 MiB files, 10 MiB per-file
    // cap, dies as generic multipart noise before per-file logic runs).
    // The outer `DefaultBodyLimit` on both capture routes below is instead
    // `max(max_request_bytes, max_file_bytes + slack)` — the combined-
    // request budget widens automatically if an operator raises
    // `max_file_bytes` past the default `max_request_bytes`, and never
    // shrinks below one file's own worst case. Own sub-router below so the
    // limit applies only to the two capture routes, not the whole tree.
    let capture_cfg = state
        .config
        .try_read()
        .ok()
        .and_then(|c| c.server.capture.clone())
        .unwrap_or_default();
    let capture_body_limit = capture_cfg.max_request_bytes().max(
        capture_cfg
            .max_file_bytes()
            .saturating_add(routes::attachments::BODY_LIMIT_SLACK),
    ) as usize;
    let api = Router::new()
        // v0.0.1 routes
        .route("/identity", get(routes::identity::get))
        // v0.34 Y1 — configured ∪ observed users (attribution directory).
        .route("/users", get(routes::users::list))
        .route("/kbs", get(routes::kbs::list))
        // The corpora of a project, and which corpora are seen outside. Names
        // only: it never answers a folder of the host.
        .route("/project-corpora", get(routes::project_corpora::get))
        // TM-track — queryable metrics snapshot (coarse always; detailed when
        // `[server] metrics = true`). A Read route, auth + loopback-bypass
        // like /identity + /stats; no rate-limit bucket.
        .route("/metrics", get(routes::metrics::get))
        .route("/metrics/usage", get(routes::metrics::usage))
        // /search lives in `rate_limited` below.
        .route("/kb/{kb}/docs", get(routes::docs::list))
        // R5 — list/query comments across a kb (folder/status/author/stale
        // filters). A read, so it sits in the un-rate-limited api tree
        // alongside `docs` (the fine-grained mutations live in
        // `review_routes` below under the review rate-limit bucket).
        .route("/kb/{kb}/reviews", get(routes::comments::list_reviews))
        // Track U — resolve by source-relative path (static `by-path`
        // segment wins over the `{id}` route below in matchit).
        .route(
            "/kb/{kb}/docs/by-path/{*path}",
            get(routes::docs::get_by_path),
        )
        // OL TIME1 — the Library time scrubber's per-artifact as-of overlay:
        // ONE batched read over the #14 façade. Static `as-of` segment wins
        // over the `{id}` route below (same matchit precedent as `by-path`).
        .route("/kb/{kb}/docs/as-of", get(routes::docs_asof::as_of))
        .route("/kb/{kb}/docs/{id}", get(routes::docs::get))
        .route("/kb/{kb}/artifact/{id}", get(routes::docs::artifact_bytes))
        // Track V — artifact version timeline + text/raw diff (read-only).
        .route(
            "/kb/{kb}/artifacts/{id}/versions",
            get(routes::versions::list),
        )
        .route("/kb/{kb}/artifacts/{id}/diff", get(routes::versions::diff))
        // OL IDEA2 — what changed since the caller's last WEB visit (#14
        // façade, #19 visit-not-read). Read-only, same posture as `diff`.
        .route(
            "/kb/{kb}/artifacts/{id}/since-visit",
            get(routes::since_visit::since_visit),
        )
        // RP-track — per-artifact reading summary (read; `?lite=true` =
        // whole-page numbers only). Shares the api tree's auth, no rate-limit.
        .route(
            "/kb/{kb}/artifacts/{id}/reading",
            get(routes::history::get_reading),
        )
        // DCB W1.B — deterministic code references extracted from the doc's
        // own bytes (`coderef/1`). Pure reads; no fan-out; kb never resolves
        // them (invariant #2/#4 — kb-code owns classification).
        .route(
            "/kb/{kb}/docs/{id}/code-refs",
            get(routes::coderefs::for_doc),
        )
        // CT-A1 (U3 parse-back) — every memory highlighted FROM this
        // artifact (the reverse of `MemoryProvenance`); fans out across
        // every memory-scoped corpus on the daemon (invariant #28).
        .route(
            "/kb/{kb}/docs/{id}/memories-from",
            get(routes::memory::memories_from),
        )
        // Corpus cursor feed — what kb-code's doc-lens sync pages over.
        // ASCENDING keyset on (extracted_at, artifact_id), wire-encoded as
        // ONE opaque `?cursor=<extracted_at>:<artifact_id>` string (R3 — not
        // `?cursor_id=`, and NOT `?since=`, which means a recency window
        // everywhere else in kb). No `/docs/` segment (matchit collision).
        .route("/kb/{kb}/code-refs", get(routes::coderefs::feed))
        // W2.11 — the generation prompt as first-class, scrub-gated content
        // (read-only; LOCAL-RENDER ONLY on strip-configured corpora).
        .route("/kb/{kb}/artifacts/{id}/prompt", get(routes::prompt::get))
        // Folder (or whole-kb) download → .zip of source artifacts. A
        // read, like `docs`; descendant-inclusive `folder=` filter.
        .route("/kb/{kb}/download", get(routes::download::get))
        // A document or a folder as an ebook: what it would hold, the file, a
        // manifest to start from, and the send to Folio.
        .route("/kb/{kb}/ebook", get(routes::ebook::get))
        .route("/kb/{kb}/ebook/plan", get(routes::ebook::plan))
        .route("/kb/{kb}/ebook/manifest", get(routes::ebook::manifest))
        .route("/kb/{kb}/ebook/send", post(routes::ebook::send))
        // The same for reading lists (`list=<kb>/<id>`) and for what is new
        // (`new=7d`), which can come from more than one kb.
        .route("/ebook", get(routes::ebook::get_collection))
        .route("/ebook/plan", get(routes::ebook::plan_collection))
        .route("/ebook/send", post(routes::ebook::send_collection))
        // The books that were sent, and which of them are kept up to date.
        .route("/ebooks", get(routes::ebooks::list))
        .route(
            "/ebooks/{key}",
            patch(routes::ebooks::keep).delete(routes::ebooks::forget),
        )
        // kb share — publish an artifact/folder to a gated/public static
        // host. POST runs the engine (deploy + gate); the reads + DELETE
        // (revoke) are cheap. Auth-gated with the rest of /api/*.
        .route("/kb/{kb}/share", post(routes::share::create))
        // Local self-contained bundle → .zip (scrubbed + in-share links
        // relativized). No host/registry; the CLI (`kb share --local`) writes it.
        .route("/kb/{kb}/share/export", post(routes::share::export))
        // Single uncompressed page → native format (scrubbed `.html`, or raw
        // `.md` source). No zip; the CLI (`kb share --page`) / SPA save it.
        .route(
            "/kb/{kb}/share/export/page",
            post(routes::share::export_page),
        )
        .route("/kb/{kb}/shares", get(routes::share::list))
        .route("/kb/{kb}/shares/{name}", delete(routes::share::delete))
        .route("/kb/{kb}/sources", get(routes::sources::list))
        .route(
            "/kb/{kb}/sources/{src}/reindex",
            post(routes::reindex::post),
        )
        .route("/kb/{kb}/reindex", post(routes::reindex::kb_post))
        // Lance dataset maintenance — compact small fragments, rebuild
        // indices, prune old manifest versions. Sibling of reindex but
        // doesn't touch source files. Synchronous: the actor serialises
        // writes anyway, so we just await the optimize pass.
        .route("/kb/{kb}/compact", post(routes::compact::post))
        // v0.9 M4 — memory ingest: render + write into the corpus dir;
        // the watcher indexes it (write-only). State-changing, so the
        // origin allowlist applies (CLI/loopback bypass).
        .route("/kb/{kb}/artifacts", post(routes::artifacts::create))
        // v0.9 M5 — `kb forget`: delete the artifact file (watcher drops
        // the row; explicit delete_by_path makes it immediate).
        .route("/kb/{kb}/artifacts/{id}", delete(routes::artifacts::delete))
        // Edit kb-tags / kb-category in the source file, then re-index
        // (write-only, like create). Same auth/origin guards as the
        // artifact mutations above.
        .route(
            "/kb/{kb}/artifacts/{id}/meta",
            patch(routes::artifacts::patch_meta),
        )
        .route("/events", get(routes::events::get))
        .route("/events.schema.json", get(routes::schema::enum_get))
        .route(
            "/events/schema/{kind}/{version}",
            get(routes::schema::per_type),
        )
        // v0.1 additions (topic 11 §B)
        .route(
            "/settings",
            get(routes::settings::get).patch(routes::settings::patch),
        )
        // CE — read/edit the daemon's kb.toml; PUT persists + restarts.
        .route("/config", get(routes::config::get).put(routes::config::put))
        // L2 — runtime FILE log level (reload handle; live, no restart).
        .route(
            "/log-level",
            get(routes::log_level::get).put(routes::log_level::put),
        )
        .route("/stats", get(routes::stats::cross))
        .route("/kb/{kb}/stats", get(routes::stats::per_kb))
        .route("/kb/{kb}/sources/{src}/pause", post(routes::sources::pause))
        .route(
            "/kb/{kb}/sources/{src}/resume",
            post(routes::sources::resume),
        )
        .route("/kb/{kb}/errors", get(routes::errors::list))
        .route(
            "/kb/{kb}/errors/{err}/dismiss",
            post(routes::errors::dismiss),
        )
        .route(
            "/kb/{kb}/errors/{err}/apply-fix",
            post(routes::errors::apply_fix),
        )
        // X3 (v0.24) — per-file exclusion. POST removes the doc via the
        // KeepUserData cascade (comments + history survive) and gates every
        // ingest seam; DELETE re-includes + force-reindexes. The {path}
        // segment is the percent-encoded source-relative path (`%2F` for
        // `/` — axum decodes a single segment, matchit splits first).
        .route(
            "/kb/{kb}/exclusions",
            get(routes::exclusions::list).post(routes::exclusions::create),
        )
        .route(
            "/kb/{kb}/exclusions/{path}",
            delete(routes::exclusions::remove),
        )
        // Quarantine inspection + un-quarantine. List filters open
        // errors by retry_count >= QUARANTINE_THRESHOLD-1 to find
        // artifacts the indexer gave up on; restore clears the rows,
        // removes the sidecar, and re-emits watch.modify (force=true)
        // so the indexer retries with a clean retry-counter.
        .route("/kb/{kb}/quarantine", get(routes::quarantine::list))
        .route(
            "/kb/{kb}/quarantine/restore",
            post(routes::quarantine::restore),
        )
        .route(
            "/kb/{kb}/quarantine/restore-all",
            post(routes::quarantine::restore_all),
        )
        // GS-track — the static `report` segment wins over `{id}` (matchit
        // static-priority); artifact ids are 12-hex so no real id collides.
        .route("/kb/{kb}/graph/report", get(routes::graph::report))
        .route("/kb/{kb}/graph/{id}", get(routes::graph::get))
        // CT-F5 — corpus-health SLOs. Read + an append-only snapshot write.
        // Ordinary `auth_bearer` surface, deliberately NOT loopback-only:
        // nothing here is a tree/ref mutation or unscrubbed transcript text,
        // and the write appends a row of four numbers to a log that changes
        // no behaviour anywhere (surfaced, never enforced).
        .route("/kb/{kb}/slo", get(routes::slo::get))
        .route("/kb/{kb}/slo/snapshot", post(routes::slo::snapshot))
        .route("/kb/{kb}/slo/snapshots", get(routes::slo::snapshots))
        // v0.6 R1 — per-kb history snapshots, cheap GETs.
        .route("/kb/{kb}/runs", get(routes::sources::runs_list))
        .route("/kb/{kb}/queries", get(routes::search::queries_list))
        // GC-B3 — cross-kb zero-hit corpus-gap report (scope=all fan-out,
        // invariant #28), the queries-ring sibling to `/stats`.
        .route(
            "/queries/zero-hit",
            get(routes::search::queries_zero_hit_all),
        )
        // v0.6 T1 — frequency-sorted tag aggregator for the SPA left rail.
        .route("/kb/{kb}/tags", get(routes::tags::list))
        // Q-track — category/status/severity facet buckets for the search rail.
        .route("/kb/{kb}/facets", get(routes::facets::list))
        // Resurface — deterministic pull-only queue (open comments + unfinished
        // reads); design in docs/research/kb-resurface-queue-2026-07.html.
        .route("/kb/{kb}/resurface", get(routes::resurface::list))
        // W2.2 — on-this-day + session echoes: a deterministic date-join
        // (created/read/worked-on vs 1-3yr + 6mo anniversaries), sibling to
        // resurface above — separate endpoint so its own scoring never rides
        // through resurface's golden-pinned comment/read term contract.
        .route("/kb/{kb}/echoes", get(routes::echoes::list))
        // Unit 2 — the desk radiator: a deterministic, per-(kb, UTC day)
        // HTML+inline-SVG "day at a glance" document (an e-ink panel's ONE
        // fixed URL) or its JSON data twin (SPA `/ambient`, `kb daycard`);
        // content-negotiated in `routes::daycard::wants_json`. Reuses
        // resurface/history/list_docs exactly like echoes/timeline above —
        // no rate-limit bucket needed (same read-class shape).
        .route("/kb/{kb}/daycard", get(routes::daycard::get))
        // v0.8 G1 — folder tree (descendant-inclusive counts) for the
        // gallery left rail's expandable folder filter.
        .route("/kb/{kb}/folders", get(routes::folders::list))
        // F3b — batch folder rename (prefix rewrite via relocate engine).
        .route(
            "/kb/{kb}/folders/rename",
            post(routes::relocate::rename_folder),
        )
        // F3b — single-artifact move/rename (path-derived id remaps).
        .route("/kb/{kb}/docs/{id}/move", post(routes::relocate::move_doc))
        // L1 — resolve a 12-hex id, source-relative path, or unique
        // filename/suffix to a single artifact (drives `kb find` and
        // the `--path` flag on `kb comments`).
        .route("/kb/{kb}/lookup", get(routes::lookup::lookup))
        // The same question over every corpus, session, board and terminal: what
        // is this link, id or name. A POST for the reason given at
        // `/sessions/find`.
        .route("/lookup", post(routes::lookup_all::lookup))
        // Cross-artifact edges (kind = 'link'); backs the SPA atlas view.
        .route("/kb/{kb}/edges", get(routes::atlas::list_edges))
        // W1.B — deterministic c-TF-IDF cluster labels, refreshed on every
        // atlas recompute/recluster. Plain read (one small sqlite scan, no
        // memoization needed), so it rides the base api tree rather than
        // `atlas_routes`'s recompute/recluster rate limiter below.
        .route("/kb/{kb}/atlas/labels", get(routes::atlas::labels))
        // W2.3a — true (embedding-space) nearest neighbors for one doc.
        // Sibling of atlas/labels above: plain read, no rate-limit bucket.
        .route("/kb/{kb}/atlas/similar/{id}", get(routes::atlas::similar))
        // M-a — the FULL-corpus atlas point set in one memoised scan (fixes
        // the paged `?projection=atlas` gallery route silently truncating
        // the map past its 200-doc default limit). Sibling of atlas/labels
        // + atlas/similar above: plain read, no rate-limit bucket.
        .route("/kb/{kb}/atlas/points", get(routes::atlas::points))
        // W3 T-b — the corpus time-lapse: the frame list, and one frame's
        // points server-side Procrustes-aligned against another. Same
        // posture as atlas/labels + atlas/points above: small bounded
        // sqlite scans, no rate-limit bucket.
        .route("/kb/{kb}/atlas/history", get(routes::atlas::history_list))
        .route(
            "/kb/{kb}/atlas/history/{id}",
            get(routes::atlas::history_show),
        )
        // Explicit operator retention (the insert path already self-prunes
        // to DEFAULT_ATLAS_FRAMES_KEEP=24) — a plain-enough sqlite DELETE
        // that it doesn't need `atlas_routes`'s recompute/recluster bucket.
        .route(
            "/kb/{kb}/atlas/history/prune",
            post(routes::atlas::history_prune),
        )
        // W3 F-b — the dual-field atlas: an operator-hand-placed JSON
        // Canvas overlay (fixed per-kb sidecar, same "store what parses"
        // posture as boards) plus the machine-vs-operator displacement
        // score. Same read/write posture as boards below: no rate-limit
        // bucket, no index interaction whatsoever. See `routes::atlas_field`
        // module doc for the storage ruling.
        .route(
            "/kb/{kb}/atlas/field",
            get(routes::atlas_field::get_field).put(routes::atlas_field::put_field),
        )
        .route(
            "/kb/{kb}/atlas/field/disagreement",
            get(routes::atlas_field::disagreement),
        )
        // v0.6+ H2 — per-user activity log: artifact opens (with
        // scroll-resume), search queries, comments authored.
        // The GET shares the api tree's auth + loopback bypass; the
        // POST family is rate-limited via `history_routes` below
        // (deep-review M7).
        .route("/kb/{kb}/history", get(routes::history::get_list))
        // W2.10 — per-UTC-day event density for the gallery's activity
        // calendar (bounded GROUP BY, no rate-limit bucket needed — same
        // read-class shape as history/echoes/facets above).
        .route(
            "/kb/{kb}/history/calendar",
            get(routes::history::get_calendar),
        )
        // C-a — four day-bucketed lanes (created/read/session/comment)
        // sharing one UTC-day axis: the reflection canvas's foundation.
        // Same read-class shape as history/calendar/echoes/facets above —
        // no rate-limit bucket needed.
        .route("/kb/{kb}/timeline", get(routes::timeline::list))
        // Q1 — fleet-wide cold load for the SPA stale-anchors dashboard;
        // walks every kb's persisted `.anchors-stale.json` sidecar.
        .route("/anchors/stale", get(routes::anchors::list_stale))
        // v0.10 K2 — anchor corkboard. Cross-kb list + per-kb pin/unpin.
        // SPA-facing name "anchors"; internally the table is `corkboard`
        // so the existing stale-anchor sidecar (above) keeps its name.
        .route("/anchors", get(routes::anchors::list))
        // Z4 — fleet-wide open-comments inbox. Cross-kb read: every OPEN
        // kb-comments/1 comment across all corpora, newest activity first,
        // fanned out (#28). Sibling of /anchors + /sessions (plain api tree
        // auth + loopback bypass; no rate-limit bucket).
        .route("/inbox", get(routes::inbox::list))
        // v0.40 TN1/TN2 — the private-NOTE browser. Cross-kb like /inbox
        // (fanned out, invariant #28) and lists PRIVATE COMMENTS ONLY: there
        // is no `visibility` param on this route and there must never be one,
        // because a note is by definition what the agent must not see. The
        // filter axes are `?kb=`, repeatable-AND `?tag=`, `?q=` and
        // `?status=` — the SPA's `/review-notes` page, not `/notes` (which is
        // kb Markdown note artifacts, a different entity). Same auth posture
        // as `/inbox` (plain api tree + loopback bypass, no rate-limit
        // bucket).
        .route("/review-notes", get(routes::review_notes::list))
        // Desk v2 — federated handoff aggregate. Cross-kb read of indexed
        // `handoff/` docs (invariant #28 fan-out). Same auth posture as
        // `/inbox` (plain api tree + loopback bypass, no rate-limit bucket).
        .route("/desk", get(routes::desk::list))
        // CT-D1 — the ONE deterministic, budgeted context pack: recall +
        // recollect POINTERS + open comments on matching artifacts + the
        // kb-local code_refs summary, composed in-process (no lane is a new
        // read). Cross-kb, fanned out (#28); same auth posture as /inbox
        // above (plain api tree + loopback bypass, no rate-limit bucket) —
        // it composes reads the caller could already make one at a time.
        .route("/context", get(routes::context::get))
        // OL IDEA5 — "since you left": the PROJECT axis (sessions + their
        // commits + slate posts, grouped by project) since a time. Same auth
        // posture as /context (plain api tree + loopback bypass, no
        // rate-limit bucket): every field is already bearer-visible via
        // /api/sessions* and /api/slates*; this route narrows, never widens.
        .route("/changes", get(routes::changes::get))
        // Turn block — in-process composition of the reads `kb context` and
        // `kb recall` already serve. Same auth posture as `/context`.
        .route("/turn", get(routes::turn::get))
        // W2.15b — the tribal-knowledge proposal inbox: post-session memory
        // CANDIDATES (agent-authored) land in a per-kb `.proposals/` queue;
        // approve fires the same write path `POST .../artifacts` uses.
        // Submit is a write (sibling of `/kb/{kb}/artifacts` above — same
        // auth/origin posture, no rate-limit bucket); the fleet GET is a
        // plain fanned-out read, sibling of `/inbox` above.
        .route("/kb/{kb}/proposals", post(routes::proposals::submit))
        .route("/proposals", get(routes::proposals::list))
        .route(
            "/kb/{kb}/proposals/{id}/approve",
            post(routes::proposals::approve),
        )
        .route(
            "/kb/{kb}/proposals/{id}/reject",
            post(routes::proposals::reject),
        )
        .route(
            "/kb/{kb}/anchors/{artifact_id}",
            post(routes::anchors::pin).delete(routes::anchors::unpin),
        )
        // v0.14 S3 — sessions feature. Cross-kb list of memory-session
        // artifacts (`kb-category=memory-session`), per-session detail,
        // and per-session memory rows. SSE: session.captured /
        // session.deleted carry `{kb, artifact_id, session_id, ...}`.
        .route("/sessions", get(routes::sessions::list))
        // A1 — folder facet. Registered before `/{session_id}` so the static
        // segment wins over the dynamic capture.
        .route("/sessions/folders", get(routes::sessions::folders))
        // W7 (R15/LF-1) — the Tier-1 stat-only presence probe. Static,
        // registered before `/{session_id}` for the same reason as every
        // other static segment on this route family; loopback-only HARD
        // (LF-5, checked INSIDE the handler — see `routes::sessions::presence`).
        .route("/sessions/presence", get(routes::sessions::presence))
        // LSC-2 (`docs/research/kb-live-sessions-cockpit-2026-08.html` §6)
        // — the live-sessions cockpit's daemon side. Daemon-wide (NOT
        // `{kb}`-scoped, unlike almost everything else on this route
        // family — a beat arrives before any capture exists to attribute
        // it to). `auth_bearer` applies normally (this whole `api` tree's
        // layer, below) — deliberately NOT loopback-only, unlike
        // `/sessions/presence`/`/sessions/{id}/live` above: see
        // `routes::sessions::live_status`'s doc comment for why serving
        // metadata (not raw transcript bytes) under the ordinary auth
        // posture is safe here. Static, registered before `/{session_id}`.
        .route("/terms", get(routes::terms::list))
        .route("/terms", post(routes::terms::launch))
        .route("/terms/media/{sha256}", get(terminal::media::serve))
        .route("/terms/{id}", patch(routes::terms::set_meta))
        .route("/terms/{id}/ticket", post(routes::terms::ticket))
        .route("/terms/{id}/paste", post(routes::terms::paste))
        .route("/terms/{id}/enter", post(routes::terms::enter))
        .route("/terms/{id}/keys", post(routes::terms::keys))
        .route("/terms/{id}/kill", post(routes::terms::kill))
        .route("/terms/{id}/pause", post(routes::terms_pause::pause_term))
        .route("/terms/{id}/resume", post(routes::terms_pause::resume_term))
        .route(
            "/terms/{id}/keep",
            axum::routing::put(routes::terms_pause::keep_on).delete(routes::terms_pause::keep_off),
        )
        .route(
            "/terms/{id}/go-on",
            axum::routing::put(terminal::go_on::turn_on).delete(terminal::go_on::turn_off),
        )
        .route("/terms/order", post(terminal::order::place))
        .route("/terms/order/automatic", post(terminal::order::automatic))
        .route("/terms/memory", get(routes::terms_pause::memory))
        .route("/terms/typed", get(routes::terms_pause::typed))
        .route("/terms/restart", get(terminal::restart_api::get))
        .route("/terms/restart/{id}", get(terminal::restart_api::details))
        .route("/terms/restart/reopen", post(terminal::restart_api::reopen))
        .route("/terms/restart/go-on", post(terminal::restart_api::go_on))
        .route("/terms/restart/done", post(terminal::restart_api::done))
        .route(
            "/terms/restart/auto",
            axum::routing::put(terminal::restart_api::auto),
        )
        .route("/terms/way", get(terminal::way::plan))
        .route("/terms/{id}/way", get(terminal::way::step))
        .route("/terms/{id}/go-back", post(terminal::way::go_back))
        .route("/terms/{id}/return", post(terminal::way::go_to))
        .route(
            "/terms/{id}/look",
            axum::routing::put(terminal::look::set_look),
        )
        .route("/terms/{id}/take-size", post(routes::terms::take_size))
        .route("/terms/{id}/read", get(routes::terms::read))
        .route("/terms/{id}/history", get(routes::terms::history))
        .route("/terms/{id}/grid", get(routes::terms::grid))
        // kbt2 FXLS — list and download files from a terminal's working
        // area (terminal tier; the `gate_read` gate runs in each handler).
        .route("/terms/{id}/ls", get(terminal::files_read::ls))
        .route("/terms/{id}/file", get(terminal::files_read::file))
        // kbt2 CHGDIFF — the working-tree diff of one file against HEAD
        // (terminal tier; `gate_read` runs in the handler).
        .route("/terms/{id}/diff", get(terminal::files_diff::diff))
        // The changed files those diffs belong to (same gate).
        .route("/terms/{id}/changes", get(terminal::files_diff::changes))
        // The copies of its repository either can read instead (same gate).
        .route("/terms/{id}/copies", get(terminal::files_diff::copies))
        // EXEC — run one command line on the terminal's host (terminal
        // tier; `gate` runs in the handler, then `[terminal] exec`).
        .route("/terms/{id}/exec", post(terminal::exec::exec))
        .route(
            "/terms/{id}/conversation/tail",
            get(terminal::conv_tail::tail),
        )
        // AGENTS: what the agents of the session do, and the turns of one of
        // them (terminal tier; `gate_read` runs in each handler).
        .route("/terms/{id}/agents", get(terminal::agents_read::agents))
        .route(
            "/terms/{id}/agents/{agent}/tail",
            get(terminal::agents_read::agent_tail),
        )
        // AGENTDATA: one of them at a glance, its whole request, and the steps
        // of one kind (the same gate and the same check of the name).
        .route(
            "/terms/{id}/agents/{agent}/about",
            get(terminal::agents_about::about),
        )
        .route(
            "/terms/{id}/agents/{agent}/asked",
            get(terminal::agents_about::asked),
        )
        .route(
            "/terms/{id}/agents/{agent}/steps",
            get(terminal::agents_about::steps),
        )
        // kbt2 FXSAVE — the verbatim original of a kept file (same gate and
        // download shape as `/file`; the path comes only from the artifact id).
        .route(
            "/terms/{id}/kept/{artifact_id}",
            get(terminal::files_read::kept_blob),
        )
        // FILEDELETE: delete one file that was sent into a terminal, and its
        // copy in kb (`gate` runs in the handler).
        .route(
            "/terms/{id}/files/{name}",
            delete(terminal::file_delete::delete_file),
        )
        // kbt2 FXKEPT — the list of kept files (static; `gate_read` in the handler).
        .route("/terms/files/kept", get(terminal::files_read::kept_list))
        .route(
            "/terms/{id}/release-size",
            post(routes::terms::release_size),
        )
        .route("/terms/{id}/resize", post(routes::terms::resize))
        .route(
            "/terms/{id}/viewer-close",
            post(routes::terms::viewer_close),
        )
        .route("/terms/{id}/ws", get(terminal::ws::upgrade))
        // BROWSER: the hidden browser of the agent, watched, taken over and
        // given back (terminal tier; the gate runs in each handler, then
        // `[terminal] browser`).
        .route("/terms/{id}/browser", get(terminal::browser_routes::status))
        .route(
            "/terms/{id}/browser/take",
            post(terminal::browser_routes::take),
        )
        .route(
            "/terms/{id}/browser/give",
            post(terminal::browser_routes::give),
        )
        .route(
            "/terms/{id}/browser/input",
            post(terminal::browser_routes::input),
        )
        .route(
            "/terms/{id}/browser/keep",
            post(terminal::browser_routes::keep),
        )
        .route(
            "/terms/{id}/browser/forget",
            post(terminal::browser_routes::forget),
        )
        .route(
            "/terms/{id}/browser/ticket",
            post(terminal::browser_routes::ticket),
        )
        .route("/terms/{id}/browser/ws", get(terminal::browser_ws::upgrade))
        // RUNS: the commands of an answer in a small terminal of their own
        // (terminal tier; the gate runs in each handler, then `[terminal] exec`).
        .route(
            "/terms/{id}/runs",
            get(terminal::runs_routes::list).post(terminal::runs_routes::start),
        )
        .route(
            "/terms/{id}/runs/programs",
            post(terminal::runs_routes::programs),
        )
        .route("/terms/{id}/runs/{run}/go", post(terminal::runs_routes::go))
        .route(
            "/terms/{id}/runs/{run}/stop",
            post(terminal::runs_routes::stop),
        )
        .route(
            "/terms/{id}/runs/{run}/close",
            post(terminal::runs_routes::close),
        )
        .route(
            "/terms/{id}/runs/{run}/size",
            post(terminal::runs_routes::size),
        )
        .route(
            "/terms/{id}/runs/{run}/text",
            get(terminal::runs_routes::text),
        )
        .route(
            "/terms/{id}/runs/{run}/ticket",
            post(terminal::runs_routes::ticket),
        )
        .route("/terms/{id}/runs/{run}/ws", get(terminal::runs_ws::upgrade))
        // kbt2 PQSTORE — the per-project prompt queue (terminal tier; the
        // gate runs in each handler). Outside `/terms/` so no `{id}` route
        // can shadow it.
        .route("/term-prompts", get(terminal::prompts::marked))
        .route("/term-prompts/{project}", get(terminal::prompts::list))
        .route("/term-prompts/{project}", post(terminal::prompts::add))
        .route(
            "/term-prompts/{project}/{item}",
            patch(terminal::prompts::patch),
        )
        .route(
            "/term-prompts/{project}/{item}",
            delete(terminal::prompts::delete),
        )
        .route(
            "/term-prompts/{project}/{item}/send",
            post(terminal::prompts::send),
        )
        // The saved launches (terminal tier; the gate runs in each handler).
        .route("/term-launches", get(terminal::launches::list))
        .route("/term-launches", post(terminal::launches::add))
        .route("/term-launches/{id}", patch(terminal::launches::patch))
        .route("/term-launches/{id}", delete(terminal::launches::delete))
        // The projects the operator works on, for the launcher (same tier, same gate).
        .route("/term-starts", get(terminal::starts::list))
        // The folder of a new project, made by the runner (same tier, same gate).
        .route("/term-folders", post(terminal::folders::make))
        // A separate copy of a project for a new session (same tier, same gate).
        .route("/term-copies", get(terminal::own_copies::plan))
        .route("/term-copies", post(terminal::own_copies::make))
        // A new project from a repository (same tier, same gate).
        .route("/term-clones", get(terminal::clones::list))
        .route("/term-clones", post(terminal::clones::make))
        .route("/term-clones/look", post(terminal::clones::look))
        .route("/term-clones/mine", get(terminal::clones::mine))
        .route("/term-clones/{key}", post(terminal::clones::act))
        .route(
            "/terms/{id}/first-message",
            post(terminal::clones::first_message),
        )
        // When each session was last looked at (same tier, same gate).
        .route("/term-looked", get(terminal::looked::list))
        .route("/term-looked", post(terminal::looked::write))
        // The ideas for a project: read and written like a slate; what starts one,
        // now or when its turn comes, is of the terminal tier and has its gate in
        // the handler.
        .route("/ideas", get(terminal::ideas::list))
        .route("/ideas", post(terminal::ideas::add))
        .route("/ideas/{id}", patch(terminal::ideas::patch))
        .route("/ideas/{id}", delete(terminal::ideas::delete))
        .route("/ideas/{id}/start", post(terminal::ideas::start))
        .route("/ideas/{id}/line", put(terminal::ideas::into_line))
        .route("/ideas/{id}/line", delete(terminal::ideas::out_of_line))
        .route("/ideas/queue", put(terminal::ideas::set_queue))
        // The named groups of terminals: an agent may only fill the empty place of
        // its own terminal (`join`, `new`); what makes, moves and closes for the
        // operator is of the terminal tier and has its gate in the handler.
        .route("/groups", get(terminal::groups::list))
        .route("/groups", post(terminal::groups::add))
        .route("/groups/join", post(terminal::groups::join))
        .route("/groups/new", post(terminal::groups::make))
        .route("/groups/place", post(terminal::groups::place))
        .route("/groups/{id}", patch(terminal::groups::patch))
        // A window of one group or project as an app on a phone: its manifest and
        // icons. Terminal tier, with the gate for what a browser asks for itself.
        .route(
            "/windows/{kind}/{key}/{file}",
            get(terminal::window_app::get),
        )
        // The operator's rules for new sessions (same tier, same gate).
        .route("/term-rules", get(terminal::rules::list))
        .route("/term-rules", put(terminal::rules::write))
        // The pull requests the sessions in the terminals opened (same tier).
        .route("/term-pulls", get(terminal::pulls::list))
        .route("/term-pulls/merge", post(terminal::pulls::merge_asked))
        // The devices that get push messages (same tier, same gate).
        .route("/term-push", get(terminal::push::list))
        .route("/term-push", post(terminal::push::add))
        .route("/term-push/quiet", put(terminal::push::set_quiet))
        .route("/term-push/{id}", delete(terminal::push::delete))
        .route("/term-push/{id}/test", post(terminal::push::test))
        // One line from an agent to those devices and onto its row. Not of the
        // terminal tier: the CLI brings the token (the beat's posture).
        .route("/tell", post(terminal::tell::tell))
        // kbt2 CMDSTORE — the command-catalogue overlay (terminal tier; the gate
        // runs in each handler). A static path wins over the bare
        // `/terms/{id}`, so `commands` is never read as a terminal id.
        .route("/terms/commands", get(terminal::command_store::get))
        .route("/terms/commands", put(terminal::command_store::put))
        .route("/terms/commands", delete(terminal::command_store::delete))
        // SEARCH — one text in every terminal, in the body (terminal tier;
        // the gate runs in the handler; a static path like `commands`).
        .route("/terms/search", post(terminal::search::search))
        // The same text in the captured conversations (terminal tier; the gate
        // runs in the handler).
        .route("/terms/search/past", post(terminal::search_past::search))
        // The queue of heavy jobs on the host (terminal tier; the gate runs in
        // each handler). A static path like `search`; `{id}` is a job's.
        .route("/terms/turns", get(terminal::turns::list))
        .route("/terms/turns/{id}", post(terminal::turns::act))
        // "Move here" for a session that runs outside kb (terminal tier, as
        // above). `{sid}` is a session's id.
        .route(
            "/terms/move/{sid}",
            get(routes::terms_move::view).post(routes::terms_move::press),
        )
        // How much of each plan on the host is used (terminal tier; the gate
        // runs in the handler).
        .route("/usage-limits", get(terminal::usage_limits::get))
        // Whose tokens the last hours were (terminal tier, as above).
        .route("/usage-by-session", get(terminal::usage_by_session::get))
        // The one search in conversations. A read: it is a POST because the
        // words travel in the body, and a proxy logs whole addresses. The same
        // posture as `/sessions/recollect`; the terminal tier has its own
        // (`/terms/search/past`). Static, so it wins over `/{session_id}`.
        .route("/sessions/find", post(routes::sessions_find::find))
        // PEERMSG: the session at the other end of a message, asked when one is
        // opened. A read, and a POST for the same reason.
        .route("/sessions/other-end", post(routes::session_other_end::find))
        .route("/sessions/beat", post(routes::sessions::beat))
        // LIVEWORDS — kb's omp extension reports the message being written,
        // while somebody looks (the beat's posture; memory only, answered by
        // the terminal tier's tail route alone).
        .route("/sessions/writing", post(terminal::conv_tail_words::report))
        .route(
            "/sessions/went-back",
            post(terminal::conv_tail_back::report),
        )
        .route("/sessions/live-status", get(routes::sessions::live_status))
        // OL PRES1 — which files live agent sessions are touching. Same
        // posture as `live-status` directly above (`auth_bearer`, identical
        // for loopback and bearer peers); the scrub is structural — the
        // registry only keeps root-relative paths. See
        // `routes::sessions::live_touches`.
        .route(
            "/sessions/live-touches",
            get(routes::sessions::live_touches),
        )
        // The search over the posts of every board. Not under `/slates/`, where
        // it would be the name of a board. A POST for the reason given at
        // `/sessions/find`; it writes nothing, not even a cursor.
        .route("/slates-search", post(routes::slates_search::search))
        // Which word of a search is nowhere, and what could be meant. A POST for
        // the same reason, and a read too.
        .route("/search/words", post(routes::search_words::words))
        // SL2 (`docs/research/kb-slate-design-2026-09.html` §9) — the
        // per-project blackboard. Daemon-wide (NO `{kb}` segment: a slate
        // keys on a PROJECT, and a project maps to several kbs or none —
        // D2), mounted here beside `/sessions/beat` because it shares that
        // family's posture exactly: `auth_bearer` from this tree's layer
        // below, deliberately NOT loopback-only, so the SPA behind
        // Authelia works (§8). The one exception is `DELETE …?purge=true`,
        // which checks loopback INSIDE the handler like
        // `/sessions/presence`. Static segments (`/posts`, `/delta`, …)
        // are registered after the `/{slug}` root; axum's matcher prefers
        // the longer literal path, so no ordering trap here — but the
        // `{id-or-seq}` capture MUST stay under `/posts/` for the same
        // reason `/sessions/{session_id}` sits after its static siblings.
        .route("/slates", get(routes::slates::list))
        .route(
            "/slates/{slug}",
            get(routes::slates::get).delete(routes::slates::purge),
        )
        .route(
            "/slates/{slug}/posts",
            get(routes::slates::posts).post(routes::slates::append),
        )
        .route(
            "/slates/{slug}/posts/{key}",
            get(routes::slates::post_detail),
        )
        .route("/slates/{slug}/delta", get(routes::slates::delta))
        .route("/slates/{slug}/history", get(routes::slates::history))
        // D27 (v0.42) — the REPORTED cursor. A mutation, deliberately not
        // folded into any GET: nothing here is written by a read.
        .route("/slates/{slug}/cursor", post(routes::slates::cursor))
        .route(
            "/slates/{slug}/asks/close",
            post(routes::slates::close_asks),
        )
        .route("/slates/{slug}/close", post(routes::slates::close))
        .route("/slates/{slug}/reopen", post(routes::slates::reopen))
        .route("/slates/{slug}/rotate", post(routes::slates::rotate))
        // GAPI1 — the operator's view of the guest tier. Each handler answers
        // a bodiless 404 when `[guest]` is absent or off. `pause` narrows and
        // rides plain `auth_bearer`; `resume` widens and is gated IN THE
        // HANDLER (`routes::guest_gate`). GAPI2 adds the operator's decisions
        // on drops under `/guest/drops`: `reject` narrows (plain bearer plus the
        // Origin rule), `restore` and `promote` widen (gated in the handler).
        .route("/guest", get(routes::guest_api::overview))
        .route("/guest/drops", get(routes::guest_api::drops_list))
        .route("/guest/drops/{id}", get(routes::guest_api::drop_get))
        .route(
            "/guest/drops/{id}/promote",
            post(routes::guest_api::promote),
        )
        .route("/guest/drops/{id}/reject", post(routes::guest_api::reject))
        .route(
            "/guest/drops/{id}/restore",
            post(routes::guest_api::restore),
        )
        .route("/guest/log", get(routes::guest_api::log))
        .route("/guest/pause", post(routes::guest_api::pause))
        .route("/guest/resume", post(routes::guest_api::resume))
        // kbt2 DISP12 (sessctl U1.2) — the READ surface of the dispatch
        // ledger. `auth_bearer` from this tree's layer; each handler
        // answers an empty 404 when `[dispatch] enabled` is false. Nothing
        // here writes the ledger or emits an event.
        .route("/dispatch", get(routes::dispatch_api::list))
        .route("/dispatch/{id}", get(routes::dispatch_api::show))
        // kbt2 DISP22 (sessctl U2.2) — `kind=start`: the first WRITE route of
        // the dispatch tier. Same `auth_bearer`, same empty 404 when
        // `[dispatch] enabled` is false; the handler classifies the caller
        // (operator through the SPA gate, else a claimed agent).
        .route("/dispatch", post(routes::dispatch_start::start))
        // kbt2 DISP14 (sessctl U1.4) -- the OPERATOR-ONLY mutations, each
        // gated IN THE HANDLER with the terminal-tier gate (exact Origin,
        // intent header, token callers refused, no loopback bypass), plus
        // the policy read the board needs. Static segments win over `{id}`.
        .route("/dispatch/policy", get(routes::dispatch_ops::policy))
        .route("/dispatch/pause", post(routes::dispatch_ops::pause))
        .route("/dispatch/resume", post(routes::dispatch_ops::resume))
        .route("/dispatch/hands-off", post(routes::dispatch_ops::hands_off))
        .route(
            "/dispatch/{id}/approve",
            post(routes::dispatch_ops::approve),
        )
        .route("/dispatch/{id}/deny", post(routes::dispatch_ops::deny))
        // kbt2 DISP35 (sessctl U3.4) -- the omp extension's claim/report
        // seam. Loopback or the daemon token (the claim answer carries raw text), claimed
        // agents only, never operator-labelled; same `auth_bearer`, same
        // empty 404 when `[dispatch]` is off.
        .route("/dispatch/{id}/claim", post(routes::dispatch_claim::claim))
        .route(
            "/dispatch/{id}/report",
            post(routes::dispatch_claim::report),
        )
        // kbt2 DISP36 (sessctl U3.5) -- the daemon half of a side question
        // by linked fork: hand the asking CLI the resume id and cwd once the
        // ask is released, and record the fork's answer. Loopback or the daemon token,
        // claimed agents only; the daemon spawns nothing.
        .route("/dispatch/{id}/fork", post(routes::dispatch_ask::fork))
        .route(
            "/dispatch/{id}/fork-report",
            post(routes::dispatch_ask::fork_report),
        )
        // kbt2 DISP42 (sessctl U4.2) -- the Claude permission hook. The two
        // hook routes admit loopback or the daemon token (DISPHOST) and claimed agents only, and a
        // bodiless 404 unless `[dispatch] permission_hook` is on; the
        // decision sits behind the terminal-tier gate; `permit` is an agent
        // PROPOSAL that always waits for the operator.
        .route("/dispatch/perm", post(routes::dispatch_perm::post))
        .route(
            "/dispatch/perm/{id}",
            get(routes::dispatch_perm::poll_route),
        )
        .route(
            "/dispatch/perm/{id}/giveup",
            post(routes::dispatch_perm::giveup),
        )
        .route(
            "/dispatch/{id}/perm-decision",
            post(routes::dispatch_perm::decision),
        )
        .route("/dispatch/{id}/permit", post(routes::dispatch_perm::permit))
        // kbt2 DISP45 (sessctl U4.5) -- the keys fallback for a blocked
        // permission dialog with no hook request: the offer the card draws
        // and the operator's tap. Both are a bodiless 404 unless
        // `[dispatch] keys_fallback` is on, and sit behind the terminal-tier
        // gate (no token caller, no loopback bypass, no CLI verb).
        .route("/dispatch/keys-offer", get(routes::dispatch_keys::offer))
        .route("/dispatch/keys-answer", post(routes::dispatch_keys::answer))
        // kbt2 DISP43 (sessctl U4.3) -- the operator's standing permission
        // rules: create and revoke behind the terminal-tier gate (no token
        // caller, no agent), the list readable by the plain bearer so the
        // CLI can show it. A bodiless 404 unless `[dispatch] permission_hook`
        // is on. The static `rules` segment wins over `/dispatch/{id}`.
        .route(
            "/dispatch/rules",
            get(routes::dispatch_rules::list).post(routes::dispatch_rules::create),
        )
        .route(
            "/dispatch/rules/{id}/revoke",
            post(routes::dispatch_rules::revoke),
        )
        .route(
            "/dispatch/{root}/stop-chain",
            post(routes::dispatch_ops::stop_chain),
        )
        // kbt2 DISP41 (sessctl U4.1) -- answer a Claude AskUserQuestion from
        // outside the terminal: the hook records the question, polls for the
        // answer and gives up. Loopback-only; a bodiless 404 unless
        // `[dispatch] enabled` and `[dispatch] ask_hook` are both on.
        .route(
            "/dispatch/question",
            post(routes::dispatch_question::record),
        )
        .route(
            "/dispatch/question/{id}",
            get(routes::dispatch_question::poll),
        )
        .route(
            "/dispatch/question/{id}/giveup",
            post(routes::dispatch_question::giveup),
        )
        // W3.A/P4 — the projects facet (registry-merged rollup cards).
        // Static, before `/{session_id}`.
        .route("/sessions/projects", get(routes::sessions::projects))
        // P7 — narrative threads (sessions clustered into continued efforts).
        .route("/sessions/threads", get(routes::sessions::threads))
        // P8 — materialise a thread into an editable kb-list/1 list.
        .route(
            "/sessions/threads/save",
            post(routes::sessions::save_thread),
        )
        // R3 — `kb recollect`: semantic "has this been done?" over session
        // digests. Static segment, registered before `/{session_id}`.
        .route("/sessions/recollect", get(routes::sessions::recollect))
        // v0.44 X3 (A4.f6) — `kb sessions backfill-project-key` through the
        // daemon: the storage actor stays the single writer of index.db.
        .route(
            "/sessions/backfill-project-key",
            post(routes::sessions::backfill_project_key),
        )
        // V0047 — `kb sessions backfill-tree` through the daemon: the
        // storage actor stays the single writer of index.db.
        .route(
            "/sessions/backfill-tree",
            post(routes::sessions::backfill_tree),
        )
        // Which session was opened from which: what an agent reports of its own
        // command, and `kb sessions backfill-tree --links`.
        .route("/sessions/links", post(crate::session_links::report))
        .route(
            "/sessions/backfill-links",
            post(crate::session_links::backfill),
        )
        // `kb sessions relink-files`: where the stored session files lead,
        // recomputed after `[host_paths]` or a corpus folder changed.
        .route(
            "/sessions/relink-files",
            post(routes::session_documents::relink_files),
        )
        // R9 — research rollups + the activity funnel (static, before dynamic).
        .route(
            "/sessions/research-rollup",
            get(routes::sessions::research_rollup),
        )
        .route("/sessions/funnel", get(routes::sessions::funnel))
        // v0.44 F10 — recall-hook coverage (landed vs lost per harness).
        // Static segment, registered before `/{session_id}`.
        .route(
            "/sessions/recall-coverage",
            get(routes::sessions::recall_coverage),
        )
        // W6 — the project ledger (moonshots M4): a view over existing
        // primitives grouped by UTC day. Static, before `/{session_id}`.
        .route("/sessions/ledger", get(routes::sessions::ledger))
        // A6 — sessions grouped into pieces of work by a fixed named
        // ladder (kb-session-work/1). Static, before `/{session_id}`.
        .route("/sessions/work", get(routes::sessions::work))
        // kb-code Wave 0 (W0.6) — the sha→session reverse lookup + the flat
        // bulk commit-map feed. Static segments, registered before
        // `/{session_id}` so they win over the dynamic capture.
        .route("/sessions/by-commit", get(routes::sessions::by_commit))
        .route("/sessions/commit-map", get(routes::sessions::commit_map))
        // W4/R8/ADD-2 — the grokclaude job join: which session(s) invoked (or,
        // from W5, ARE) this job ulid. Static prefix, registered before
        // `/{session_id}` for the same reason as `by-commit`/`commit-map`.
        .route("/sessions/by-job/{ulid}", get(routes::sessions::by_job))
        // Which sessions ran in this kb terminal, from their captures. Not a
        // terminal-tier route: see the handler.
        .route(
            "/sessions/by-terminal/{term}",
            get(routes::sessions::by_terminal),
        )
        // W2/R11/C-16 — the by-artifact join: which session (if any) is
        // BEHIND this capture artifact, and whether it's the newest capture.
        // Single-kb (kb is in the path, no fan-out); static prefix registered
        // before `/{session_id}` (though `by-artifact` can never collide with
        // a session id positionally — it's under its own `{kb}/{artifact_id}`
        // 2-segment tail, not `/sessions/{session_id}`).
        .route(
            "/sessions/by-artifact/{kb}/{artifact_id}",
            get(routes::sessions::by_artifact),
        )
        .route("/sessions/{session_id}", get(routes::sessions::get))
        .route(
            "/sessions/{session_id}/memories",
            get(routes::sessions::memories),
        )
        // MI-W4.2c — the PULL side of `/memories` above: what this session's
        // `kb-recall` hook actually injected.
        .route(
            "/sessions/{session_id}/recalls",
            get(routes::sessions::recalls),
        )
        .route(
            "/sessions/{session_id}/touches",
            get(routes::sessions::touches),
        )
        // A4/A6 — the session's file-activity manifest (read/edit/write,
        // in-corpus links + out-of-corpus plain paths).
        .route("/sessions/{session_id}/files", get(routes::sessions::files))
        // S9 — the per-session decisions log (steering moments).
        .route(
            "/sessions/{session_id}/decisions",
            get(routes::sessions::decisions),
        )
        // P5 — the git actions the session produced.
        .route(
            "/sessions/{session_id}/commits",
            get(routes::sessions::commits),
        )
        // MI-W4.6 — provenance thread 3rd hop: per-commit touched-file
        // staleness (on-demand git read, no new storage).
        .route(
            "/sessions/{session_id}/commits/{sha}/files",
            get(routes::sessions::commit_files),
        )
        // R4 — the research / tool-usage signals the session produced.
        .route(
            "/sessions/{session_id}/research",
            get(routes::sessions::research),
        )
        // The name a person gives the session.
        .route(
            "/sessions/{session_id}/name",
            get(crate::session_names::read).put(crate::session_names::write),
        )
        // SP3 — stream a portable `.kbsession.zip` (manifest + raw transcript)
        // for cross-machine `claude -r` resume via `kb sessions pull`. Forces
        // the redaction floor on a non-loopback client (invariant #4/#11).
        .route(
            "/sessions/{session_id}/export",
            get(routes::sessions::export),
        )
        // Cross-harness handoff BRIEF (kb-handoff/1) rendered from the newest
        // capture; brief only (the native-session transplant needs host
        // files: CLI only). Forces the redaction floor on a non-loopback
        // client exactly as `/export` does (invariant #4).
        .route(
            "/sessions/{session_id}/handoff",
            get(routes::session_handoff::handoff),
        )
        // W3.R-b — the session-replay/1 timeline: prompts, tool calls, edits,
        // commits and decisions on the transcript's own clock, each beat
        // resolved to (kb, artifact, heading). Forces the redaction floor on a
        // non-loopback client exactly as `/export` does (invariant #4) — the
        // wire carries verbatim prompt text and edit snippets.
        .route(
            "/sessions/{session_id}/replay",
            get(routes::sessions::replay),
        )
        // W2/R1 — the `session-view/1` interpreted IR (`fields=`/`turns=`
        // projection) and the decoded-JSONL raw twin. Same redaction-floor
        // posture as `/replay`/`/export` (invariant #4).
        .route("/sessions/{session_id}/view", get(routes::sessions::view))
        .route("/sessions/{session_id}/raw", get(routes::sessions::raw))
        // W7 (R15/LF-3b) — the live-tail delta route: loopback-only HARD
        // (checked inside the handler, LF-5 — a stricter posture than
        // `/view`/`/raw`'s scrub-floor-and-serve, since a live transcript is
        // unscrubbed mid-flight content). Polled by the SPA follow-mode
        // panel + `kb sessions read --follow`, never a standing stream (#24).
        .route("/sessions/{session_id}/live", get(routes::sessions::live))
        // R5 — the session<->comments link: open review comments on the
        // in-corpus artifacts this session touched.
        .route(
            "/sessions/{session_id}/comments",
            get(routes::sessions::session_comments),
        )
        // A7 — the reverse link: which sessions touched this artifact.
        .route(
            "/artifacts/{kb}/{artifact_id}/sessions",
            get(routes::sessions::artifact_sessions),
        )
        // R2 — `kb why <file>`: the sessions that touched a file + the
        // reasoning (prompt/decisions/commits) that produced it.
        .route("/why", get(routes::sessions::why))
        // RP-track — what the human READ in the SPA during the session window
        // (the read-counterpart to /touches).
        .route(
            "/sessions/{session_id}/readings",
            get(routes::sessions::readings),
        )
        // A3 — one daemon-rendered session card (kb-session-card/1) with
        // paged children, derived read over other lanes' readers.
        .route(
            "/sessions/{session_id}/card",
            get(routes::session_card::card),
        )
        .route(
            "/sessions/{session_id}/children",
            get(routes::session_card::children),
        )
        // BRIEF13 — the budgeted, quote-only session brief
        // (kb-session-brief/1): derived, surfaced-never-scored, persisted
        // nowhere.
        .route(
            "/sessions/{session_id}/brief",
            get(routes::session_brief::brief),
        )
        // RL-track (v0.18) — reading lists. Multiple named, ordered lists
        // per kb; entries target a whole artifact or an anchored section;
        // read state derived from reading progress. Cross-kb GET fan-out;
        // per-kb CRUD. SSE: list.created/.updated/.deleted +
        // list.entry.added/.updated/.removed (+ the indexer hook's
        // list.entry.anchor_stale/_resolved).
        .route("/lists", get(routes::lists::index))
        .route("/kb/{kb}/lists", post(routes::lists::create))
        .route(
            "/kb/{kb}/lists/{id}",
            get(routes::lists::detail)
                .patch(routes::lists::update)
                .delete(routes::lists::delete),
        )
        .route(
            "/kb/{kb}/lists/{id}/entries",
            post(routes::lists::add_entry),
        )
        .route(
            "/kb/{kb}/lists/{id}/entries/{eid}",
            patch(routes::lists::update_entry).delete(routes::lists::remove_entry),
        )
        .route("/kb/{kb}/lists/{id}/export", get(routes::lists::export))
        .route("/kb/{kb}/lists/{id}/import", post(routes::lists::import))
        .route("/kb/{kb}/lists/{id}/prune", post(routes::lists::prune))
        // List → self-contained offline .zip (ordered entries + generated TOC).
        // Same engine as /share/export; skipped tombstones via x-kb-share-skipped.
        .route(
            "/kb/{kb}/lists/{id}/share/export",
            post(routes::share::export_list),
        )
        // W2.4 — Boards v1: a JSON Canvas `.canvas` geometry sidecar per
        // reading list, corpus-resident but index-INERT (`.canvas` is
        // unmapped in every kb's ExtensionMap — no lance row, no reindex,
        // no index_generation bump). GET serves the raw doc (or the empty
        // default); PUT replaces it wholesale. SSE: board.updated {kb,
        // list_id}. See `routes::boards` module doc.
        .route(
            "/kb/{kb}/boards/{list_id}/canvas",
            get(routes::boards::get_canvas).put(routes::boards::put_canvas),
        )
        // N-track — notes / todo-lists. A note is a Markdown artifact
        // (`kb-category=note`); these routes add body editing (toggle a
        // checkbox, rewrite text) on top of the artifact machinery.
        // Cross-kb GET fan-out; per-kb CRUD + toggle/append. SSE:
        // note.created / .updated / .deleted.
        .route("/notes", get(routes::notes::list_all))
        .route(
            "/kb/{kb}/notes",
            get(routes::notes::list).post(routes::notes::create),
        )
        .route(
            "/kb/{kb}/notes/{id}",
            get(routes::notes::get_one)
                .patch(routes::notes::update)
                .delete(routes::notes::delete),
        )
        .route("/kb/{kb}/notes/{id}/toggle", post(routes::notes::toggle))
        .route(
            "/kb/{kb}/notes/{id}/tasks",
            post(routes::notes::append_task),
        )
        // Wikilinks / backlinks — notes as connective tissue. `[[…]]` in a
        // note resolves to a corpus artifact; edges ride the existing graph.
        // outgoing+backlinks for one note · backlinks for any artifact ·
        // `[[` autocomplete. All pure reads (intra-kb edges; no fan-out).
        .route("/kb/{kb}/notes/{id}/links", get(routes::notes::note_links))
        .route("/kb/{kb}/backlinks/{id}", get(routes::links::backlinks))
        .route("/kb/{kb}/wikilinks/suggest", get(routes::links::suggest))
        // CT-F3 — unlinked mentions: the DERIVED queue of docs whose prose
        // names another artifact with no edge to show for it, and the one
        // explicit verb that authors a suggested `[[wikilink]]` into a
        // Markdown source. The report never persists anything; apply is the
        // only mutation, and it re-derives the mention before splicing.
        .route(
            "/kb/{kb}/links/suggest",
            get(routes::links::suggest_unlinked),
        )
        .route("/kb/{kb}/links/apply", post(routes::links::apply_unlinked))
        // v0.9 M3 — agent-memory recall: ranked fan-out across the
        // in-scope memory corpora. A cross-kb read; sits in the api tree
        // (inherits auth + loopback bypass; no rate-limit bucket).
        .route("/memory/recall", get(routes::memory::recall))
        // The same population by project, for the Memory page. Read-only.
        .route("/memory/groups", get(routes::memory::groups))
        // MI-W1.2 — memory census: paginated per-corpus artifact scan +
        // recall-usage stats. Single-kb (`?kb=`), unlike `/memory/recall`'s
        // cross-corpus fan-out.
        .route("/memory/census", get(routes::memory::census))
        // MI-W3.1 — on-demand cross-corpus duplicate report. Read-only;
        // never mutates.
        .route("/memory/dupes", get(routes::memory::dupes))
        // MI-W4.4 — the bounded, DERIVED hygiene triage queue. Read-only;
        // never mutates.
        .route("/memory/triage", get(routes::memory::triage))
        // KNOW2 — what the owner said of a memory: one press, its Undo, the
        // list of what is set aside, one memory to read, and the Undo of a
        // correction.
        .route("/memory/verdicts", get(routes::memory::verdicts::list))
        .route(
            "/kb/{kb}/memories/{artifact_id}",
            get(routes::memory::about::get),
        )
        .route(
            "/kb/{kb}/memories/{artifact_id}/verdict",
            get(routes::memory::verdicts::read)
                .put(routes::memory::verdicts::put)
                .delete(routes::memory::verdicts::remove),
        )
        .route(
            "/kb/{kb}/memories/{artifact_id}/replaces",
            delete(routes::memory::correction::undo),
        )
        // v0.10 M2 — memory pinning + daemon-wide decay policy.
        .route(
            "/kb/{kb}/memories/{artifact_id}/pin",
            post(routes::memory::pin_memory).delete(routes::memory::unpin_memory),
        )
        .route(
            "/kb/{kb}/memories/{artifact_id}/promote",
            post(routes::memory::promote),
        )
        // MI-W3.2b — the ONE mutable memory meta via the API (everything
        // else stays immutable; see `patch_meta`'s doc comment).
        .route(
            "/kb/{kb}/memories/{artifact_id}/salience",
            patch(routes::memory::patch_salience),
        )
        // MI-W2.4a — `kb memory log`'s data source: one supersede chain,
        // walked both directions.
        .route(
            "/kb/{kb}/memories/{artifact_id}/lineage",
            get(routes::memory::lineage),
        )
        // CT-B2 — the memory-side reverse of `memory_recalls`: every
        // session that recalled this memory, fanned out across the
        // daemon (the ledger lives with the RECALLING session's kb).
        .route(
            "/kb/{kb}/memories/{artifact_id}/recalled-by",
            get(routes::memory::recalled_by),
        )
        // CT-F1 — the memory↔commit EXACT-ID join: every commit that cited
        // this memory via a `Kb-Memory:` trailer. Same fan-out shape and
        // same placement rationale as `recalled-by` above (the rows live
        // with the RECORDING session's kb, not the memory's own).
        .route(
            "/kb/{kb}/memories/{artifact_id}/commits",
            get(routes::memory::committed_in),
        )
        // L6 — memory ↔ kb link mutations. PUT replaces the whole set;
        // POST/DELETE on /links/{target_kb} toggle a single edge. Read
        // via GET (used by the SPA popover; the recall response also
        // carries the link set inline so this is a fallback).
        .route(
            "/kb/{kb}/memories/{artifact_id}/links",
            get(routes::memory_links::get).put(routes::memory_links::replace),
        )
        .route(
            "/kb/{kb}/memories/{artifact_id}/links/{target_kb}",
            post(routes::memory_links::add).delete(routes::memory_links::remove),
        )
        .route(
            "/memory/policy",
            get(routes::memory::get_policy).put(routes::memory::put_policy),
        )
        // MI-W2.4c — EPOCH HONESTY marker for temporal-query caveats.
        .route("/memory/tombstone-era", get(routes::memory::tombstone_era))
        // v0.13 Q4 — daemon-wide saved-queries store.
        .route(
            "/saved-queries",
            get(routes::saved_queries::list).post(routes::saved_queries::upsert),
        )
        .route(
            "/saved-queries/{name}",
            delete(routes::saved_queries::delete),
        )
        // S5 admin — destructive operations gated by the SPA Settings
        // tab's type-the-name ConfirmModal. All mutate via the storage
        // actor (single-writer invariant); each emits a distinguishable
        // SSE event so subscribers can react without polling.
        //   DELETE /api/kb/{kb}                 — wipe lance + sqlite
        //                                         history/errors/edges
        //   POST   /api/kb/{kb}/history/purge   — wipe history only
        //   POST   /api/shutdown                — signal graceful drain
        .route("/kb/{kb}", delete(routes::drop::delete))
        .route("/kb/{kb}/history/purge", post(routes::history::purge))
        .route("/shutdown", post(routes::shutdown::post));

    // v0.4 B1 + v0.5 Q1 — rate-limited subset, three sub-routers so
    // each endpoint family gets its own per-token bucket. The /export
    // endpoint shares the review limiter (same .review file = same
    // /min budget). All three merged INTO the api tree below so they
    // inherit the auth layer.
    let search_routes = Router::new()
        .route("/search", get(routes::search::get))
        .layer(from_fn_with_state(search_limiter, rate_limit));
    let atlas_routes = Router::new()
        .route("/kb/{kb}/atlas/recompute", post(routes::atlas::recompute))
        .route("/kb/{kb}/atlas/recluster", post(routes::atlas::recluster))
        // W3 T-d — the RECONSTRUCTED backfill: N back-dated frames laid out
        // from today's embeddings over each mtime cut point's doc subset.
        // Lives in THIS bucket (not beside the plain history reads) because
        // it is the same class of expensive whole-corpus write as recompute
        // — N layouts instead of one — and shares its single-flight slot.
        .route(
            "/kb/{kb}/atlas/history/backfill",
            post(routes::atlas::history_backfill),
        )
        .layer(from_fn_with_state(atlas_limiter, rate_limit));
    // Y-track — comment attachment upload + serve. Shares the review
    // rate-limit bucket (same .review file = same /min budget). Carries the
    // ONLY router body-size limit (every other route is small JSON); the
    // stage handler does the precise per-file streaming enforcement.
    let attachment_routes = Router::new()
        .route(
            "/kb/{kb}/review/{id}/attachments",
            post(routes::attachments::stage),
        )
        .route(
            "/kb/{kb}/review/{id}/attachments/{aid}",
            get(routes::attachments::serve),
        )
        // Y4 — upload-and-adopt to an existing comment/reply (the CLI
        // one-shot + the SPA "add to a posted comment"), and detach.
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/attachments",
            post(routes::attachments::upload_to_comment),
        )
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/attachments/{aid}",
            delete(routes::attachments::detach_comment),
        )
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/replies/{rid}/attachments",
            post(routes::attachments::upload_to_reply),
        )
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/replies/{rid}/attachments/{aid}",
            delete(routes::attachments::detach_reply),
        )
        .layer(DefaultBodyLimit::max(attachment_body_limit))
        .layer(from_fn_with_state(review_limiter.clone(), rate_limit));
    // U2 (v0.25 quick capture) — the per-kb capture upload. Own sub-router
    // (same reason as attachment_routes above) purely for the DefaultBodyLimit;
    // merged into the api tree below so it inherits auth + the loopback-CORS
    // outer layer like every other /api/* route. Not rate-limited (mirrors
    // the memory-ingest `POST /kb/{kb}/artifacts`, also an occasional write).
    let capture_routes = Router::new()
        .route("/kb/{kb}/capture", post(routes::capture::create))
        .route("/kb/{kb}/desk", post(routes::desk::create))
        .route(
            "/kb/{kb}/artifacts/{id}/content",
            put(routes::artifacts::put_content),
        )
        .layer(DefaultBodyLimit::max(capture_body_limit));
    // T18 — the phone Drive image upload. Own sub-router purely for its
    // body limit (the cap plus slack; the handler enforces the exact cap),
    // merged into the api tree below BEFORE `auth_bearer` exactly like
    // `capture_routes`, so it inherits host_guard and auth. The terminal
    // gate itself runs in the handler, as for every `/api/terms` route.
    let terminal_upload_routes = Router::new()
        .route("/terms/{id}/upload", post(terminal::upload::terms_upload))
        .layer(DefaultBodyLimit::max(terminal::upload::UPLOAD_BODY_LIMIT));
    // FXUP — the any-file door: the handler takes the raw `Body` stream, so
    // the extractor limit below is advisory only; the enforcement is the
    // handler's Content-Length cap (32 MiB) plus its running byte count.
    let terminal_files_routes = Router::new()
        .route("/terms/{id}/files", post(terminal::upload::terms_files))
        .layer(DefaultBodyLimit::max(terminal::upload::FILE_BODY_LIMIT));
    // FXSAVE — keep a working-area file in the files corpus: a tiny JSON
    // body on its own sub-router so its 4 KiB limit is separate from the
    // upload door's.
    let terminal_files_keep_routes = Router::new()
        .route(
            "/terms/{id}/files/keep",
            post(terminal::upload::terms_files_keep),
        )
        // KEEPPLANS: the same for a session, which may have no terminal.
        .route("/terms/files/keep", post(terminal::keep_left::keep_left))
        .layer(DefaultBodyLimit::max(terminal::upload::KEEP_BODY_LIMIT));
    let review_routes = Router::new()
        // R8 — the whole-document write POST is retired; the CLI (R6) and
        // SPA (R7) both mutate through the fine-grained endpoints below.
        // GET stays (initial load, export, `kb comments show`, SSE refetch).
        .route("/kb/{kb}/review/{id}", get(routes::review::get))
        .route(
            "/kb/{kb}/review/{id}/export",
            post(routes::review::post_export),
        )
        // R5 — fine-grained comment mutations. Each runs the load →
        // typed-mutation → save sequence under `review_lock`; clients send
        // a delta instead of the whole document + If-Match.
        .route(
            "/kb/{kb}/review/{id}/comments",
            post(routes::comments::add_comment),
        )
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}",
            patch(routes::comments::edit_comment).delete(routes::comments::delete_comment),
        )
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/replies",
            post(routes::comments::add_reply),
        )
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/replies/{rid}",
            patch(routes::comments::edit_reply).delete(routes::comments::delete_reply),
        )
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/anchor",
            patch(routes::comments::set_anchor),
        )
        // v0.40 TN1/TN2 — set a comment's tags and/or its private-note
        // flag. Beside `/anchor` because both are "re-point this comment at
        // something" PATCHes on the same row; a no-op (G8) skips the save
        // and the SSE, so the SPA's tag chips and 🔒 toggle are free to
        // re-fire without churning the file or re-notifying every tab.
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/meta",
            patch(routes::comments::set_comment_meta),
        )
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/resolve",
            post(routes::comments::resolve),
        )
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/keep",
            post(routes::comments::keep),
        )
        .route(
            "/kb/{kb}/comments/{id}/keep",
            post(routes::comments::keep_memory),
        )
        .route(
            "/kb/{kb}/review/{id}/comments/{cid}/unresolve",
            post(routes::comments::unresolve),
        )
        .route(
            "/kb/{kb}/review/{id}/resolve-all",
            post(routes::comments::resolve_all),
        )
        .route(
            "/kb/{kb}/review/{id}/unresolve-all",
            post(routes::comments::unresolve_all),
        )
        // W2.15a — three-state review verdict (comment/approve/request-
        // changes), distinct from any individual comment's status. POST sets
        // (creates the review file on absence, mirroring `add_comment`);
        // DELETE clears it (404s on absence, mirroring `delete_comment`).
        .route(
            "/kb/{kb}/review/{id}/verdict",
            post(routes::comments::set_verdict).delete(routes::comments::clear_verdict),
        )
        .route(
            "/kb/{kb}/review/{id}/apply",
            post(routes::comments::apply_batch),
        )
        .route(
            "/kb/{kb}/review/{id}/import",
            post(routes::comments::import),
        )
        .layer(from_fn_with_state(review_limiter, rate_limit));
    // M7: rate-limited history POSTs. Sub-router so the 600/min/token
    // cap stacks only on these endpoints (the GET `/kb/{kb}/history`
    // lives above and shares the api tree's auth, no rate-limit).
    // RP-track: the reading beacon rides the same limiter (comparable
    // volume to scroll — throttled one-in-flight on the parent).
    let history_routes = Router::new()
        .route("/kb/{kb}/history/open", post(routes::history::post_open))
        .route(
            "/kb/{kb}/history/scroll",
            post(routes::history::post_scroll),
        )
        .route(
            "/kb/{kb}/history/search",
            post(routes::history::post_search),
        )
        .route(
            "/kb/{kb}/history/reading",
            post(routes::history::post_reading),
        )
        // The read/unread mark of a document: the same person, the same store.
        .route(
            "/kb/{kb}/artifacts/{id}/mark",
            put(routes::history::put_mark),
        )
        .layer(from_fn_with_state(history_limiter, rate_limit));

    // BPH-B2: the SPA's error beacon. Ordinary auth_bearer /api route (the
    // layer below), rate-limited in its own sub-router; the 4 KiB body cap
    // is enforced in the handler. The GET sits in the same router (a read,
    // but cheap and bounded).
    let client_errors_routes = Router::new()
        .route("/client-errors", post(routes::client_errors::post))
        .layer(from_fn_with_state(client_errors_limiter, rate_limit));

    // Which page of the web app was opened (`crate::usage_counts`). The body
    // cap is enforced in the handler.
    let page_count_routes = Router::new()
        .route("/metrics/page", post(routes::metrics::page))
        .layer(from_fn_with_state(page_count_limiter, rate_limit));

    let api = api
        .merge(search_routes)
        .merge(atlas_routes)
        .merge(review_routes)
        .merge(attachment_routes)
        .merge(capture_routes)
        .merge(terminal_upload_routes)
        .merge(terminal_files_routes)
        .merge(terminal_files_keep_routes)
        .merge(history_routes)
        .merge(client_errors_routes)
        .merge(page_count_routes)
        .route("/client-errors", get(routes::client_errors::get))
        // v0.4 A2 — bearer-token auth on matched /api routes.
        // Loopback bypass keeps local CLI/TUI/SPA flows working without
        // a token; non-loopback requests need `Authorization: Bearer <t>`
        // when the daemon's token file is populated.
        //
        // The 404 fallback is registered AFTER this layer so a missing
        // path is 404 problem+json even without credentials (distinct from
        // 401, and not the outer SPA shell). count_requests + CORS are
        // applied AFTER the fallback so they still wrap it: 404s are
        // counted, and a cross-origin client can read the problem body.
        .layer(from_fn_with_state(auth_state, auth_bearer))
        .fallback(routes::dispatch::api_not_found)
        // N7 — count every request reaching /api/*, including the 404
        // fallback above. Cheap atomic add; the ticker in lib.rs converts
        // to a per-second rate and emits a `metrics.tick` SSE event.
        .layer(from_fn_with_state(state.metrics.clone(), count_requests))
        // SW3: outermost — loopback-only CORS on reads, so a browser page
        // served by ONE local daemon can read GETs (incl. the
        // `/api/events` stream) from OTHER local daemons: the
        // multi-daemon fleet. GET-only (writes stay same-origin +
        // origin_allowlist-gated); no credentials; predicate keeps
        // non-loopback websites blind to the API. Outermost so the
        // headers also land on auth/limiter error responses — a
        // cross-origin fetch must be able to READ its 401/429.
        .layer(
            CorsLayer::new()
                .allow_origin(AllowOrigin::predicate(|origin, _| {
                    origin.to_str().map(is_loopback_web_origin).unwrap_or(false)
                }))
                .allow_methods([Method::GET]),
        )
        // SEC-02 — the DNS-rebinding `Host` guard, OUTERMOST on /api
        // (axum's `.layer()` is last-called-is-outermost, so this is the
        // last `.layer()` on the nest): it must decide BEFORE
        // `auth_bearer` and before the loopback bypass hands a rebound
        // request operator authority. Deliberately NOT on the top-level
        // router — the artifact iframe is served on
        // `<id>.artifacts.localhost`, which a Host allowlist would
        // break; the SPA fallback is guarded INSIDE `routes::dispatch::fallback`
        // (a refused Host gets the plain shell - permalink shells read the
        // corpus for OG meta).
        .layer(from_fn_with_state(state.origin.clone(), host_guard));

    // U2 (v0.25 quick capture) TRAP — the Web Share Target action posts to
    // bare `/capture`, OUTSIDE the `/api` nest (that's the manifest's
    // `action` field — a browser share sheet can't be told to hit
    // `/api/capture`), so it does NOT inherit the api tree's auth_bearer
    // layer above. `route_layer` only wraps routes registered BEFORE the
    // call (axum's contract — see `docs/routing/route_layer.md`), so this
    // route + its layers must be built as their own tiny router and merged
    // in below BEFORE `/healthz`/`.fallback` are added, or root invariant
    // #4's fail-closed guarantee breaks for this one route on a public
    // bind. A plain top-level `.layer()` here would also re-wrap the
    // already-nested /api tree (double body-limit), which is why this is a
    // `.merge()`, not a `.layer()` chained onto the router below.
    let capture_share = Router::new()
        .route("/capture", post(routes::capture::share_target))
        .layer(DefaultBodyLimit::max(capture_body_limit))
        .route_layer(from_fn_with_state(state.auth.clone(), auth_bearer))
        // SEC-02 — `/capture` is a corpus WRITE (a quick-capture upload)
        // and sits outside the /api nest by design, so the guard above
        // does not reach it. A rebound POST /capture must be refused
        // here, not merely 401'd. `route_layer` wraps only the routes
        // registered above it — same contract as auth_bearer.
        .route_layer(from_fn_with_state(state.origin.clone(), host_guard));

    Router::new()
        .nest("/api", api)
        .merge(capture_share)
        // Prometheus text of the counters GET /api/metrics already computes.
        // Own router + route_layer (like /capture; guarded by host_guard too,
        // pinned by tests/host_guard_router.rs) so auth does not re-wrap
        // the /api tree. The `.route("/metrics")` lives in metrics.rs, not
        // here: tests/api_docs.rs prefixes every `.route` in THIS file with
        // `/api` and would clobber the JSON `/api/metrics` row. That
        // extractor needs a `/metrics` skip (same as `/healthz`) before this
        // mount can move inline — that test file is not part of this change.
        .merge(routes::metrics::prometheus_router(
            state.auth.clone(),
            state.origin.clone(),
        ))
        // `.nest("/api")` matches `/api` but not `/api/`. Without this the
        // trailing-slash prefix falls through to the SPA shell below.
        .merge(routes::dispatch::api_trailing_slash_router())
        // P0 ops — unauthenticated liveness probe. Mounted on the TOP-LEVEL
        // Router (NOT inside the /api nest), so it bypasses auth_bearer + the
        // rate limiters + count_requests + the loopback-CORS layer (all
        // /api-scoped). An explicit route wins over the Host-dispatching
        // fallback below, so it answers on EVERY origin (parent + artifact
        // subdomains). origin_allowlist (below) only gates state-changing
        // methods, so this GET passes untouched. (Mirror any change in the
        // `/healthz` skip in tests/api_docs.rs.)
        .route("/healthz", routes::health::route())
        // Non-API misses only. Unmatched /api/* is the nest fallback above,
        // not this dispatcher. Host selects artifact-subdomain serving OR
        // the parent-origin SPA shell.
        .fallback(routes::dispatch::fallback)
        .layer(from_fn_with_state(origin_state, origin_allowlist))
        .layer(
            // The terminal WS ticket rides the query string (browsers
            // cannot set headers on a WS handshake). Span fields print
            // as context on nested events at TRACE, so the default
            // span (full URI incl. query) would leak the ticket into
            // the logs. This span carries method + path only — the
            // query (and with it the ticket) never lands in a span.
            // `on_request(())` drops tower-http's "started request"
            // event, which logs the full URI the same way. The span
            // stays at DEBUG (tower-http's own default level) so no
            // INFO-level event in any handler gains a span context.
            TraceLayer::new_for_http()
                .make_span_with(|request: &axum::http::Request<axum::body::Body>| {
                    tracing::debug_span!(
                        "request",
                        http.method = %request.method(),
                        // A reader link carries its token in the path
                        // (`/r/<token>/...`); `redact_path` swaps it out so
                        // the token never lands in a span.
                        http.uri = %routes::reader::redact_path(request.uri().path()),
                    )
                })
                .on_request(()),
        )
        .with_state(state)
}
