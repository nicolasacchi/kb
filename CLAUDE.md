# kb — Claude Code project guide

A Rust daemon that indexes, searches, and serves a personal collection
of LLM-generated HTML artifacts. Ships a CLI and a single-page web UI; runs
many daemons side-by-side (fleet monitoring = SPA Settings + `kb fleet
status` + `kb events --follow`); uses BM25 + vector embeddings (bge-small)
for hybrid search.

This file orients future Claude sessions — **keep it lean**. Read
[README.md](README.md) for the project front door,
[docs/http-api.md](docs/http-api.md) + [docs/cli.md](docs/cli.md) +
[docs/kb-code.md](docs/kb-code.md) for the user-facing surface (HTTP API, CLI
verbs, the sibling daemon) and
[docs/research/index.html](docs/research/index.html) for the design rationale. The
**full architecture invariants, the file-by-file code map, and the Rust/build
pitfalls** live in
[docs/architecture-invariants.md](docs/architecture-invariants.md) (indexed below
— read the matching entry before changing a load-bearing subsystem). kb-core-only
invariants (lance schema, storage actor, atlas determinism, embedding dim per-kb)
live in [crates/kb-core/CLAUDE.md](crates/kb-core/CLAUDE.md); kb-code-server-only
invariants (its own security posture, git-argv discipline, the cmd/1 and
kbc-theme/1 registries) live in
[crates/kb-code-server/CLAUDE.md](crates/kb-code-server/CLAUDE.md), and
web-code's own (the keyboard-dispatch contract above all) live in
[web-code/CLAUDE.md](web-code/CLAUDE.md). The rest of `docs/`
covers surface specifics — deployment ([self-host.md](docs/self-host.md),
[configuration.md](docs/configuration.md)), phase-by-phase shipping notes
([spike-findings.md](docs/spike-findings.md)), web UI, authoring, and the
comment workflow.

## Layout

```
crates/
  kb-core/         lib: storage, indexer, embed, watcher, ids, types, parser,
                       atlas, review, iframe, events, config, paths, guest/*,
                       reader_tokens, boundary_search
  kb-server/       lib + bin: axum daemon (api/* + ServeDir + artifact
                       subdomains). Reader and guest Hosts are diverted before
                       routing: `routes/{reader,guest}.rs` over the shared floor
                       `routes/boundary.rs`; the operator side of the guest tier
                       is `routes/{guest_api,guest_gate}.rs`
                       ([docs/guest-agents.md](docs/guest-agents.md)). Books:
                       `src/books/` + `routes/ebook{,s}.rs`
  kb-cli/          bin (`kb`): one verb per surface ([docs/cli.md](docs/cli.md)).
                       A slate digest is printed from the daemon's `text`; the
                       CLI never renders one
  kb-term/         lib + bins (`kb-termd`, `kb-term`): host-side terminal runner,
                       operator-local client, tap. No `kb-core` edge (it would
                       pull lance/arrow into every build); `wire` is the one
                       golden-pinned wire contract. `kb-term attach|new|ls` is a
                       host-local tool, not a kb verb
  kb-ebook/        lib: EPUB from documents (`kb ebook`). Only kb-server links it;
                       no network, no clock: same input, same bytes
                       ([docs/ebooks.md](docs/ebooks.md))
  kb-embedder/     bin: embed + rerank sidecar. The ONLY crate that links ONNX
                       Runtime (#26); excluded from `--workspace` builds and CI
  kb-code-server/  lib + bin: SEPARATE sibling code-browsing daemon (port 4747).
                       Reads code; every working-tree or ref mutation is
                       loopback-only (gate table in
                       [docs/kb-code.md](docs/kb-code.md)); never writes GitHub; a
                       wrong `exact` is a release blocker. Own CI lane
                       (`just ci-code`), no ORT. Read
                       [its CLAUDE.md](crates/kb-code-server/CLAUDE.md) first
  kb-lip/          bin: generic LSP→HTTP adapter (lip/1). Hashes the on-disk bytes
                       before AND after every LSP round trip and refuses on a
                       mismatch, which is what lets kb-code mint lsp-live/exact.
                       Provider configs in `providers/`; `ci-code` lane
  kb-code-cli/     bin (`kb-code`): one verb per kb-code surface
                       ([docs/kb-code.md](docs/kb-code.md))
  kb-buildstamp/   lib: the ONLY build.rs that watches .git/HEAD, so a commit
                       re-stamps ~20 lines. BIN-only consumers (kb-cli);
                       kb-server takes the stamp at runtime via `set_build_stamp`
web/               kb's SPA: React 19 + Vite + TypeScript. `src/` routes, components,
                       hooks, api, styles; `dist/` is gitignored vite output
ui/                shared design foundation (tokens, themes, icons, shell primitives):
                       a SOURCE dir wired by tsconfig paths + Vite alias into web/
                       and web-code/; no package.json; must run under React 18 AND 19
web-code/          kb-code's SPA (React 18). Its keyboard-dispatch contract is
                       load-bearing for every bare-key binding: read
                       [its CLAUDE.md](web-code/CLAUDE.md) first.
                       `just ci-code-spa`, `just ci-code-e2e`
corpus/canon/      5 sample artifacts (frozen)
tests/e2e/         Playwright suite (iframe + SPA + multi-daemon stress)
docs/              research/ (frozen design) + the surface docs
```

What each release added to these crates is history, not orientation: see
[docs/spike-findings.md](docs/spike-findings.md) ("Crate history").

## Working with this repo

### Build + test commands

`justfile` is the canonical command list. The essentials:

```bash
just ci          # workspace fmt + clippy + tests
just ci-spa      # web/ npm ci + npm run build → web/dist/
just ci-e2e      # fast-profile build + SPA bundle + Playwright (chromium)
```

- **The full release link + lance/datafusion compile runs 20+ min cold** — on
  a shared or slow machine wrap long builds in `nice`/`ionice` (an untracked
  `CLAUDE.local.md`, when present, carries the host's exact throttle rule).
- **Daily iteration: `--profile fast`** (no LTO, `codegen-units=16`, ~3×
  faster): `cargo build --profile fast -p kb-cli`.
  Reserve `--release` for the binary the daemon runs (`~/.local/bin/kb` →
  `target/release/kb`) and tagged shipping builds. (Optional mold-linker tip:
  [docs/architecture-invariants.md](docs/architecture-invariants.md) → "Dev-environment tips".)

```bash
# Workspace sweep EXCLUDES kb-embedder so no ONNX Runtime is linked (fast). A
# bare `cargo test --workspace` unifies the `local-embedder` feature ON across
# the shared kb-core rlib and pulls ORT into everything — use --exclude:
cargo test --workspace --exclude kb-embedder --no-fail-fast
cargo clippy --workspace --exclude kb-embedder --all-targets -- -D warnings
# The ORT-linking surface (slow; static ONNX Runtime) — its own recipe:
just ci-embedder        # = cargo {clippy,test} -p kb-embedder + -p kb-core --features local-embedder
cargo fmt --all
cargo test -p kb-core <name>            # single-crate / single-test filter
```

**Platforms** (Linux · WSL2): the embedder bundles ONNX Runtime
statically (`ort-download-binaries`, fetched from CDN at build — for offline set
`ORT_LIB_PATH=<dir>`; ort-sys has no `ORT_STRATEGY`). `KB_HOME` (or `KB_STATE_DIR`/`KB_CONFIG_DIR`/
`KB_CACHE_DIR`) overrides paths — tests + containers use it since
`directories` only honours `XDG_*` on Linux. `[indexer] watch_mode = "poll"` for
WSL `/mnt/*` / network mounts. Native Windows is out of scope (WSL2 is the path).

If a per-crate test count drops unexpectedly between commits, something regressed.

## Cadence

- **Phased commits on `main`, each green-CI.** Same shape every milestone
  (v0.1 → v0.14 and on). No long-lived branches.
- Each commit: `feat(crate): summary (PhaseID)` for features, else `docs:` /
  `chore:` / `feat(spa):`. PhaseIDs are per-track letters named in the plan file.
- Co-authored-by footer on every commit, naming the model that actually drove
  the session (e.g. `Co-Authored-By: Claude Fable 5 <noreply@anthropic.com>`,
  `Co-Authored-By: Claude Opus 4.8 (1M context) <noreply@anthropic.com>`) —
  never attribute another model.
- Tag at milestone end with a multi-line annotated message summarising tracks
  + verification. Run the milestone's verification plan before tagging.

## Plan file workflow

Milestone plans live OUTSIDE the repo, in the operator's plan directory (an
untracked `CLAUDE.local.md`, when present, names the current file). They are
structured **Context → Status → Scope → Architecture → Phasing → Decisions →
Risks → Verification → Critical files** — read the current plan before starting
any phase.

When entering plan mode for a new milestone, ask the user about direction via
`AskUserQuestion` first; don't assume. Past milestones: the narrative in
[docs/spike-findings.md](docs/spike-findings.md) (plus
`git log --oneline --grep='^feat.*(v0'` — the pre-public history is kept in a
private archive, so on this repo it only covers commits since the public import).

## Architecture invariants

Load-bearing constraints — breaking them surfaces as subtle runtime failures, not
compile errors. Each entry below is only the rule you would break by accident.
**The full text, every dated amendment and the rationale are in
[docs/architecture-invariants.md](docs/architecture-invariants.md) under the same
number; read the matching entry before changing that subsystem.** kb-core-only invariants live
in [crates/kb-core/CLAUDE.md](crates/kb-core/CLAUDE.md); kb-code's own (server
+ SPA) live in
[crates/kb-code-server/CLAUDE.md](crates/kb-code-server/CLAUDE.md) and
[web-code/CLAUDE.md](web-code/CLAUDE.md).

 1. **Arrow version pinning**: lance + arrow MUST share one version (the pins in `Cargo.toml` `[workspace.dependencies]`) or RecordBatch types won't unify.
 2. **Doc↔code bridge: kb extracts HINTS, kb-code mints CLASSES, nothing is cached.** `kb_core::coderefs` is a pure extractor with a CLOSED, golden-pinned grammar; every kb-side field is a `*_hint`, in its own `code_refs` tables, never in `edges`, never a generation bump. Trust classes are computed per request in kb-code and NEVER persisted; claims are re-validated on read. One live call direction: kb-code→kb. kb-sibling/1: REFUSE BOOT when a sqlite volume's epoch is ahead of the binary; the handshake fails closed on a mismatch, an absent Hello is a legacy peer. Any artifact-id-keyed table MUST be registered in all three lifecycle registries (`CASCADE_STEPS`, `SWEEP_TABLES`, `cascade_relocate_doc`): nothing fires on an omission.
 3. **`ConnectInfo` from request extensions**, not as an extractor; a missing one fails CLOSED (not loopback).
 4. **Loopback bypass everywhere security applies (except terminal tier, KT)**: loopback = a loopback TCP peer AND a readable, all-loopback `X-Forwarded-For` chain; anything unreadable is remote; a `trusted_proxies` entry names client and user but never grants the bypass. A token-less non-loopback bind refuses to start and a token-less remote request is 401 (override `KB_ALLOW_NO_AUTH=1`, which a token registry must never tighten). An artifact `Origin` is refused on every state-changing request. Identity is resolved ONCE in `auth_bearer` (registry token > trusted-hop header > legacy token > loopback) as `Extension<Identity>`: **no route re-reads an identity header**, an untrusted peer's `Remote-User` is never read. Identity gates only comment/reply edit + delete and comment meta (owner-only), on the direct AND the batch path. *KT:* `/api/terms*` and every other terminal-tier route is gated IN THE HANDLER, first statement: `gate` on mutations, `gate_read` on GETs, `gate_navigation` for the share-sheet POST; loopback does NOT bypass, token callers are refused by default, no CLI verb, a refused request never dials the runner, and command, prompt or terminal text never rides a log, event or index. `exec` is off by default and `PUT /api/config` refuses `[terminal]` changes from a refused caller class. The daemon types into a terminal by itself only where the operator switched it on (send when done, timed launch, go on), and pauses one only under `[terminal.pause] mode = on`. *READER:* the `[reader]` Host serves `/r/{token}/…` for allowlisted corpora only: no identity, never `/api`, read-only but for two opt-in grants (comments, one user's reading state), a GET never changes state, withheld values (`live_id`, `live_path`) never enter a page. *GUEST:* the `[guest]` Host (off by default) is diverted BEFORE routing; only `/g/v1` exists, all else is ONE uniform empty 404, ONE 401 before a `kbg_` token validates, no identity minted, NO waiver on the corpus ceiling, never memory, slate, dispatch, mcp or terminal, and sessions only for a key with the `sessions` grant: read-only, in progress, under `[guest] session_roots`. Operator side: pause and reject narrow on plain auth; resume, promote and restore WIDEN and need `guest_gate`. Full tiers and canaries: see #4 in the doc before touching any route or gate.
 5. **`<template id="kb-prompt">` convention**: the per-artifact prompt bundle; don't repurpose the id. Outbound scrub may strip it; share exports and the reader and guest surfaces ALWAYS strip it, fail-closed.
 6. **Daemon-owned sidecar ledgers** (`.review/<id>.json`, `.attachments/`, `.proposals/`, and under `<state>/` slates, dispatch, guest acts and drops, term prompts, launches and pauses): never hand-edited, never indexed as truth, mutated ONLY through routes and CLI, each under its OWN lock, `seq`/`rev` minted under that lock, states derived at read time, registered in `KbPaths::state_members`. `reanchor` is the only comment-anchor rewrite. **Private notes: the hide rule is STRUCTURAL.** Every renderer, lister, indexer and COUNTER goes through `ReviewFile::visible` / `Visibility::includes` / `Comment::is_private` and takes NO opt-in parameter (a count is a leak too; `open_count` = public only). Only the two review reads take `?visibility=all`, absent = public (`GET /api/review-notes` never takes it; embed/import and backup are the deliberate lossless non-filters); mutating a note needs `X-Kb-Visibility: all`, which the CLI and agents never send; a note-only write emits no event and writes no `history` row. A file that a downgrade would corrupt is stamped with a `/2` schema so an older binary refuses it. Dispatch, guest and pause rows are surfaced, never scored; an unreadable guest ledger = everything paused.
 7. **`artifact_host_suffix` is runtime config**, threaded through parse/extract/index, never hardcoded. Host labels are `{kb_enc}--{id}` (rightmost `--` split) because ids collide across kbs; the SPA emits only qualified ones. Boundary Hosts are compared only in `OriginConfig::boundary_of`.
 8. **`history` is append-only** except scroll/`updated_at` upserts on the latest open row; `history.recorded` fires only on INSERT (exception: a reader page turn or a mark, without an `id`). A web open resumes only a web row; reader rows count words and never resume a web row. A guest read writes no history.
 9. **`kb share` engine lives in kb-core**, takes an explicit `ShareCtx`; filesystem walk or an ordered file set, not the index; export ALWAYS strips kb-prompt; tokens come from the daemon env; skipped entries are reported, never silent.
10. **Agent-memory recall = rank-position × salience × decay**, deterministic and LLM-free, times two flag-gated factors (`[memory] scoring_v2_relevance` on, `scoring_v2_stability` off) that are always shown in the decomposition. Supersede and forget drop at recall time; forget is a soft tombstone unless `purge`. Every provenance or verification signal (`flagged`, `used`, `pos`, `recalled-by`, drift) is SURFACED, NEVER SCORED: wire structs only, computed after ranking, unreachable from `kb_core::memory`'s scoring types. `visible_to` is a link filter with the INVERSE rule of `for_kb` (unlinked = visible); the CLI default `--scope auto` narrows, the route default does not. `recall --as-of` stays rejected.
11. **Sessions: the canonical id is the transcript's own `sessionId`; transcripts are EPISODIC memory.** (R0) transcripts are excluded from default search and recall; (R1) what ranks is a deterministic DIGEST, `code` is a capped (32 KiB) BM25-only evidence lane; pulled by `kb why`/`kb recollect`, **never auto-injected** (planned pointers: closed field set, absolute floor, never transcript text). Every per-session READ scopes to the NEWEST capture (`sessions.is_newest`, written only by `recompute_is_newest`) or it double-counts; segmented parts (`segment_of`) are disjoint, so only session COUNTS group logically. Joins resolve artifact_id→sqlite; lance `kb_session` is a hint. ONE interpreter (`sessions/view.rs`, `session-view/1`); presenters add no interpretation; turn ids are `t-<uuid12>`. The capture `<pre>` stays byte-identical to the source; additions go after it. Success, evidence, lineage, stats, usage and live fields are surfaced, never a rank, sort or filter term; no persisted outcome verdict. Live state: hooks push EVENTS, only `derive_state` decides, silence never flips the holder, the registry is memory-only, `session.state` fires on a change only. `/presence` and `/{id}/live` are loopback-only HARD (unscrubbed); `live-status` rides `auth_bearer` with a forced scrub. *KT:* the terminal tail is their ONE sanctioned sibling: `gate_read`, VERIFIED binding only (never the cwd hint, never the client), secrets scrubbed before interpretation, persisted nowhere, the capture wins; the message being written is answered by that route alone; `kb tell` lines are refused when the secrets scrub finds anything and are the ONE session text a push may carry; only a verified, idle session known to be saved may be paused. See #11.
12. **Meta edits rewrite the SOURCE**, scoped strictly to `kb-tags`/`kb-category` (and removing a desk draft's `kb-expires-at`); the HTML splice skips `<template>`/`<script>`/`<style>`.
13. **Web config edits = persist-to-loaded-file + in-process restart**: `serve_loop` owns the restart with rollback; bind before spawn; every spawned task watches `shutdown` and is joined in teardown. A new config key is LOCKED for refused caller classes until classified. *KT:* terminal WS relays close 1012 on restart; see #13.
14. **Versions/Diff: three sources behind one façade** (git · index snapshots · working tree; `auto` is per file). Git paths are relative to the GIT ROOT, not the corpus. One resolver (`resolve_as_of` / `memento_for`) serves every temporal surface: nearest-prior and labelled so; an instant below the oldest version is a MISS naming the floor. Per artifact only: never a corpus timeline, never a ranking. `web/src/lib/memento.ts` is golden-pinned in lock-step.
15. **Gallery row-set memo keys on the storage-actor index generation**: bump only on row-set/edge mutations; a `std::sync::Mutex` guard is never held across `.await`.
16. **Notes are Markdown artifacts, not a new entity**: `is_note` = `kb-category: note` AND Markdown; toggle index = GFM task ordinal; excluded from gallery/atlas, still searchable.
17. **Indexer ingest is a per-kb back-pressured mpsc**, NOT the shared bus: push via `IngestSink`; `blocking_send` only off the tokio worker. A lost source root deletes nothing: a mass delete is held until the files are back or the operator accepts.
18. **Comment attachments**: manifest under `review_lock`; stage → adopt → GC (ref-counted); magic-byte sniff gate; XSS-safe serve. The files corpus (`[terminal.files]`) keeps a `.kbblob` original that is never indexed or served as an artifact and is read back only through the terminal `gate_read`.
19. **Reading progress follows the history lifecycle**: cumulative `max()` upsert, seed-on-open, no SSE, no generation bump; touched ≠ read. `reading_places` is the ONE place per person and document, and every list takes state and percentage from `reading::doc_state`, never from the newest visit. The newest real time wins, not the last arrival; retention does not prune it. Only the person's own web or reader opens count: `kb cat`/`get`/`read` never mark anything read.
20. **Iframe back-button = `location.replace`, not push**: one clean history entry per artifact. Cross-origin artifact links are relayed to the parent (`kb:link-open`) for the same single router push; the host is derived from `location.host` (#7). Citation doors decorate `<code>` with ATTRIBUTES only, so anchors hold (#6).
21. **Daemon binds an IPv6 loopback companion**: best-effort `[::1]:<port>` beside IPv4 loopback; never `[::]`.
22. **Markdown composer is CodeMirror 6 + a hidden mirror `<textarea>`** that carries the per-surface aria/value for Playwright and must stay layout-present. CM6 never enters the `annotate` bundle.
23. **SPA server state = TanStack Query cache + SSE invalidation bridge**: `staleTime: Infinity`, the bridge owns invalidation, hooks carry no fetch/subscribe plumbing. Exceptions are documented and of two kinds: own SSE wiring (sessions, open note, stale anchors), or no SSE tie = finite `staleTime` + manual refresh. *KT:* terminal bytes never enter TanStack; the terminal queries and their refresh rules are listed in #23.
24. **One SSE connection per daemon per BROWSER**: a SharedWorker holds the one unfiltered `/api/events` stream; tab code uses the `sse` facade and never streams `/api/events` or opens EventSource. The worker alone advances the cursor; a gap or bfcache restore ⇒ resync; the direct fallback and `?sse=direct` are load-bearing. Events fire on a change, never per read. *KT:* terminal WebSockets are outside the worker, one per terminal the tab holds and bounded by `terminal/enginePool.ts`; only the shown one reconnects by itself; see #24.
25. **Reading lists: read state is DERIVED, anchors are `review::Anchor`** (canonical via `lists::anchor_to_json`, never hand-built JSON); mutations never bump the index generation; import and prune = one tx + one `list.updated`; the kb-list/1 grammar is golden-pinned in kb-core AND kb-cli.
26. **ONNX Runtime is isolated to kb-embedder** (feature `local-embedder`, statically bundled). The daemon embeds and reranks over IPC; never reintroduce an in-process `Reranker` in kb-server; keep kb-embedder out of `--workspace` commands.
27. **Stored `Doc.path` is canonical; ids are source-relative** (`doc_rel_path`) and must NOT change. The ONLY path change is the relocate engine (`kb mv`, the move and rename routes): `moves` intent row first, sidecars under `review_lock`, one tx rekeying every id-keyed consumer, no re-embed; old ids resolve through the moves chain. Renames made outside kb are followed (`kb_core::follow`) through the same engine; two documents' comments are never mixed.
28. **Federated multi-kb reads fan out concurrently in submission order**: `routes::buffered_join(futs, state.fanout_cap)`, `buffered` NOT `buffer_unordered`, never a serial await loop; one failing corpus is dropped, never `?`-propagated. Merges key on `(kb, id)` because ids collide; the merge is score-weighted RRF with within-arm order inviolate.
29. **Wikilinks ride the existing `edges` graph; resolution is pure + corpus-local** (id → rel path → exact title → unique basename; ambiguous is dropped). Grammar golden-pinned in `kb_core::links` AND `web/src/lib/wikilink.ts`; the SPA renders the server's resolution map and never re-resolves. Unlinked mentions are a derived queue, never auto-linked. A memory can be a link TARGET, never a SOURCE (declined; see the proof in #29).
30. **Reader chrome = one home per action; ONE merged inspector rail.** ContextBar owns the artifact verbs (four visible + More) and keeps every `data-kb-act` value and hotkey; the rail is one per reader, keyed to the FOCUSED pane, with **6** sub-tabs + comments + versions; on a phone it is ONE bottom sheet behind one button. Pane state derives purely from `?pane2=`, only an artifact may occupy a pane, and origin checks MUST use exact `isOriginOfArtifact(origin,id,kb,suffix)`, never the suffix-only test. `w` chords are doc-only in the registry. Phone rules live in `web/src/styles/phone/*`; touch targets are `var(--touch-min)`. Reading mode never rewrites artifact text.
31. **Scroll restoration keys on the full URL**, and the in-app back must replay the originating gallery URL. The page scrolls in `#main > .view`, never the window; restore is a bounded retry; the `dirty` guard stays; `ephemeralParams` strips names from the storage key only.
32. **Resilience**: `useConfirm()` is the ONLY destructive prompt (never `window.confirm`); a user-action `.catch` must `toast.err`; route ErrorBoundary uses `resetKey`, NOT `key=`. The page is never blank: boot guard, shell boundary, and a labeled `HostBoundary` around every app-wide region in `app.tsx` (test-enforced), all reporting through `lib/errorSink.ts`; `?safe=1`.
33. **Active kb is a pure function of the tab's URL**, never shared storage; `lastKb` is read once on a cold bare `/` and stays out of `patchSettings`. `DaemonDownBanner` gates on the per-daemon connected signal, not the aggregate `idle` phase.
34. **Permalink shells carry server-injected, HTML-escaped OpenGraph meta** (`spa.rs`): best-effort with a deadline, any miss → plain shell, only the parent `<head>` is touched. XSS-critical, unit-pinned.
35. **Reader→gallery deep-links go through ONE builder** (`galleryUrl`, golden-pinned); the filter grammar is SPA↔wire↔server lock-step (`galleryUrl.ts`, `fetchDocsPage`, `docs_query::matches`, `routes/docs.rs`). A new view over existing rows (brush, lasso) ends in `ids=` (cap 500, 400 on overflow, never truncated), not in a new atom; dimming is not a filter; `at` is not an atom.

**Invariant budget — 35 is the cap.** This index (and
[docs/architecture-invariants.md](docs/architecture-invariants.md)) stay at 35
numbered slots. **Adding a new architecture invariant requires retiring or
merging an existing one** — a genuinely new load-bearing constraint means one of
the current 35 has become obsolete or subsumes/is subsumed by the newcomer; find
it, don't grow to 36. Retirement OPENS a slot the newcomer fills (retired slots
keep their number so cross-references never shift): **no slot is currently
open** — slot #2 was open after kb-tui's retirement (v0.24), was refilled by
v0.34 (kb-users), and, in the DCB milestone, was merged into #4 to make room
for the doc↔code bridge; the next invariant must retire or merge one. The cap
keeps the always-loaded "you'll break this" signal legible.

## Non-goals (recorded refusals)

kb's scope boundaries are **decisions, not omissions** — the canonical list, with
the *why* for each, is [README.md → Non-goals](README.md#non-goals). The ones an
agent working here must not accidentally violate: **no in-daemon LLM** (all
ranking/recall/digest is deterministic and reproducible; LLM steps live in the
agent layer, e.g. `/kb-reflect`) · **no CRDT/multiplayer** (comments + `.review`
are the collaboration surface) · **one trust tier — identity is attribution,
not authorization** (v0.34 re-ruling: named users exist and per-user
read-state/comment authorship/API attribution are first-class, but kb never
authenticates — no passwords/sessions/roles/ACLs inside the operator tier;
every identity is a full co-operator, memory + sessions stay shared; TWO
knowing carve-outs: the opt-in `[reader]` SECOND trust boundary (a dedicated
Host, link tokens naming an explicit corpus allowlist, read-only except two
opt-in grants: comments, and one listed user's reading state; never `/api`,
never memory/sessions; amendment to #4)
and the opt-in `[guest]` THIRD boundary (a dedicated Host that reaches only
`/g/v1`; `kbg_` bearer tokens naming corpora; read, plus staged inert drops
that need operator promotion, plus a granted read-only view of sessions in
progress; never `/api`, never memory, past sessions, slate, dispatch or terminal;
amendment to #4);
`author: you|claude` is still the human↔agent role split, `user` is the
identity) · **no
in-daemon visibility/ACLs/public mode** (the corpus mount is the ACL; the two
token-gated Hosts above are the sanctioned exceptions, not a public mode; a live
public mirror = a dedicated daemon + edge allowlist, `kb share` for anything
crossing a trust boundary) · the **TUI is retired (v0.24)** (every tab's data
source had an SPA/CLI equivalent; fleet monitoring = SPA Settings + `kb fleet
status` + `kb events --follow` — don't rebuild a terminal dashboard (the
opt-in SPA session terminal, #4/#11 KT amendments, is a different thing: no
dashboard, no TUI)) · **mobile
is a reader with a capture slot** (v0.25 share-sheet/SPA capture is a one-way
staging drop, not authoring), not an editor; since 2026-11 the phone may
also DRIVE a live terminal for the operator's own sessions when `[terminal]`
is on (an operator control surface) and answer slate asks (D35), while
corpora stay read-only from mobile (except files you upload to or Keep from a
terminal, or share from the OS share sheet, into `[terminal.files]`) · the **desktop
app is archived** (`archive/kb-desktop` tag) · **no MCP server yet** (the CLI *is*
the protocol — deferred-with-trigger, a recorded ruling not an oversight) · **no
memory-benchmark arms race**. Reach for one of these before proposing a feature
that crosses it.

## Authoring artifacts (HTML destined for kb)

Canonical guide: [docs/authoring-artifacts.md](docs/authoring-artifacts.md). The
five hardest must-knows are detailed there: prompt inside `<template
id="kb-prompt">` (8 KB cap, stripped on non-loopback); real `<title>` +
`<h1>`/`<h2>` hierarchy; stable section ids (no UUIDs/timestamps); no `<base
href>` / `target="_top"` / `window.parent.*`; tags + category via `<meta>`.

## Handling SPA comments (kb-comments/1)

The full workflow — `kb find` → `kb comments list` → edit source → `reply` /
`resolve` / `reanchor`, plus the realtime `kb comments watch` loop and triage
rules — lives in [docs/comment-workflow.md](docs/comment-workflow.md). The CLI
is the only path; never edit `.review/<id>.json` directly (the daemon owns it,
ETag-protected, SPA panels listen over SSE).

## Where to find things · common pitfalls

The file-by-file code map (need → path) and the Rust/auth build pitfalls live
in [docs/architecture-invariants.md](docs/architecture-invariants.md) (sections
"Where to find things" and "Common pitfalls", which ends with the CI gates an
agent will meet). [docs/http-api.md](docs/http-api.md) owns the HTTP API canon.

## When to update these files

- **This file (`CLAUDE.md`)** — keep it lean: orientation, layout, build/test,
  cadence, plan workflow, the invariant **index**, pointers. A new invariant ⇒ add
  its one-liner to the index here *and* the full entry in
  `docs/architecture-invariants.md`. **An amendment goes to the full entry only**;
  touch the index line when the rule a session would break by accident changed,
  and then reword the line instead of appending to it. Release history goes to
  `docs/spike-findings.md`. Also update on a crate-layout change or a cadence /
  commit-convention change. Every agent session loads this file, so
  `scripts/check-claude-md.sh` (in `just doc-anchors`) caps its bytes and its
  longest line; the caps only go down.
- **[docs/architecture-invariants.md](docs/architecture-invariants.md)** — full
  invariant text, the code map, and the build pitfalls (add a pitfall once it has
  surfaced twice in a milestone).
- **[crates/kb-core/CLAUDE.md](crates/kb-core/CLAUDE.md)** — invariants that live
  entirely inside kb-core.
- **[crates/kb-code-server/CLAUDE.md](crates/kb-code-server/CLAUDE.md)** /
  **[web-code/CLAUDE.md](web-code/CLAUDE.md)** — invariants that live entirely
  inside kb-code's server or SPA respectively (its own 35-slot budget does not
  apply to these files).
- **`docs/*`** — surface specifics (authoring, comments, config, deploy, web).
  **[docs/http-api.md](docs/http-api.md)** — the HTTP API canon;
  **[docs/cli.md](docs/cli.md)** — the CLI verb list;
  **[docs/kb-code.md](docs/kb-code.md)** — the kb-code surface.
  **[README.md](README.md)** — the front door + the Non-goals canon.

Do NOT put per-feature implementation details here (code comments) or spike
findings ([docs/spike-findings.md](docs/spike-findings.md)).
