# Web SPA — developer reference

A map of the React app under `web/src/` for contributors: the
components, hooks, API layer, and the cross-cutting conventions. For the
**user-facing** view of what the UI does, see
[`web-ui.md`](web-ui.md); this doc is the internals.

Stack: React 19 + Vite + TypeScript. The daemon serves the built bundle
(`web/dist/`) via `ServeDir` at its root. State lives in the URL
(gallery filters) and `localStorage` (prefs, daemon list); everything
else comes from the daemon over HTTP + SSE.

> This is a snapshot. Prop types and return shapes drift; for the
> authoritative signature of any symbol, read the file — paths are
> given throughout. Regenerate by re-inventorying `web/src/`.

## Directory map

| Dir | What |
|---|---|
| `components/` | Presentational + container components (`*.tsx`) — the tables below cover the architecturally significant ones, not an exhaustive list; the directory has grown well past the original handful as features shipped. |
| `hooks/` | Data/state hooks (`use*.ts`) — same caveat as `components/`. |
| `api/` | daemon I/O: fetchers, types, the SSE manager, prefs, base URL. |
| `lib/` | pure helpers: sort/group, derivations, artifact-host/href, time. |
| `routes/` | Top-level views (gallery, detail, settings, anchors, and — added since this map was first written — slates/board, sessions, notes, lists, memory, search, inbox, replay, ambient). |
| `scripts/` | `annotate.ts` — injected into artifact iframes, not imported by React. |
| `terminal/` | The kb-term web terminal: panel, hub, phone composer, Conversation view, rail. |
| `sse/` · `workers/` | The SSE connection core and the SharedWorker that hosts it (invariant #24). |
| `sketch/` | `main.ts`, the script the build puts into the mermaid drawing frame. |
| `editor/` | The CodeMirror 6 composer (extensions, slash commands, live preview). |
| `styles/phone/` | Phone overrides of the base rules (`:root:root` selectors). |

## Components (`web/src/components/`)

| Component | Renders | Key props |
|---|---|---|
| `chrome/Header` | The one 44px `@kb/ui/Spine`: corpus pill (its list is `chrome/CorpusPicker`), five doors (`lib/navItems.ts`; Terminals only when the caller is admitted), search button, chips, theme, Settings and `chrome/DaemonStatus` (the status dot + popover that replaced the footer status bar). Mobile: `chrome/NavSheet` on `@kb/ui/Sheet`. | `onOpenCmdk` |
| `chrome/ProjectHereKeeper` | Nothing. Keeps `lib/projectHere.ts` right: the project of the terminal, session or board in the address, and its corpora. | (none) |
| `SaveIn` | `SaveInOptions` and `SaveInNote`: the corpora of a list where one saves, those of the project first, and who can see the chosen one. | `rows`, `at` / `kb`, `at` |
| `library/LibraryHead` | The top of the Library: name and count, Add, Search documents, folders, Filter, View, the page's `...`. | `kb`, `meta`, `phone`, `lists`, `filters`, `actions` |
| `library/FilterPanel` | The filters behind the Filter button: folder, tags, read, date, more. Reads URL params. | (reads URL/daemon) |
| `library/ViewPanel` | View, order, By folder, Compact rows. | `density`, `onDensity`, `onDone` |
| `library/ContinueReading` | Up to three begun documents, in room kept from the last visit. | `rows`, `pending`, `kb` |
| `library/DocGroups` / `library/DocList` | The documents as one box per folder (`lib/docGroups.ts`), or as one virtualized list. Both draw `library/DocRow`. | `groups` / `docs`, `kb`, `since` |
| `Cmdk` | ⌘K search modal; hybrid/keyword/semantic; navigates to detail on Enter. Offers "Go to corpus NAME" for the start of a name. | `kb?`, `onClose` |
| `Card` | Card of the Cards view: serif title, two-line excerpt, at most two tags, one meta line, 2px progress bar. | `doc`, `kb`, `progress?` |
| `ListRow` | Compact list row (id-chip, title, folder, category). | `doc`, `kb` |
| `VirtualGrid` | Window-virtualized card grid; computes columns from width; `onEnd` paginates. | `docs`, `kb`, `progress`, `onEnd?`, `hasMore?` |
| `VirtualList` | Window-virtualized list of `ListRow`. | `docs`, `kb`, `onEnd?`, `hasMore?` |
| `GallerySection` | One folder bucket (header + nested grid/list) in grouped view. | `folder`, `docs`, `kb`, `view`, `progress?` |
| `FrontPage` | The newspaper of `?view=press`. | `kb`, `kbs`, `rows`, `total`, `hasMore`, `loading` |
| `AtlasView` | Canvas 2-D scatter of `atlas_x/y/cluster` + edges; pan/zoom; hover title. | `docs`, `kb`, `onNavigate?` |
| `HistoryTimeline` | Chronological opens/searches/comments, grouped by day. | (reads daemon) |
| `FolderTree` | Recursive expandable folder picker for `library/FilterPanel`. | `nodes`, `active`, `onSelect` |
| `FolderBreadcrumb` | `All folders › a › b`, the path of the open folder; click to go up. | `path`, `onNavigate` |
| `CapabilityGlyphs` | Up to 4 capability glyphs (code/table/svg/interactive/longread). Also exports `glyphsFor(doc)`. | `doc` |
| `TagPill` | Monospace tag pill; `accent` uses the tag color. | `tag`, `accent?` |
| `ReadingChip` | Progress bar + % (or green ✓ when done). | `pct`, `isDone`, `compact?` |
| `chrome/ContextBar` | Detail-view chrome row: back chip · breadcrumb · four visible actions (annotate while reviewing, add to list, share, More); the More menu (`data-kb-act="more"`) holds anchor, copy-link, split, folio, fullscreen, bare and exclude. Retired the v0.6 `FloatingPill` at v0.12 X1 finish. | `kb`, `id`, `title`, `folder`, `filename`, `isIndex`, `sourceRelative`, `position`, `total`, `onPrev`, `onNext`, `reviewActive`, `annotateMode`, `onToggleAnnotate`, `commentCount`, `inspectorOpen`, `onToggleInspector`, `onFullscreen`, `onOpenComments`, `bareUrl`, `folio`, `onToggleFolio`, `reading`, `splitMode`, `onSplit`, `flow` |
| `PreviewInspector` | The panel beside a document (360px, `reader/DockGrip` changes it), on the shared frame `@kb/ui/SidePanel`. The shell keeps what outlives a tab; the bodies are `inspector/{About,Links,Folder,Sessions}Tab`, and Comments and Versions come from the route as `panelSlot`. On a phone the same component is the reader's sheet (`asSheet`). | `kb`, `doc`, `panelMode`, `panelSlot?` |
| `TocSpy` | Right-edge TOC mini-spy beside the iframe (a thin rail when the page's box is under 860px); subscribes to `kb:toc` + `kb:section` postMessages from the runtime and posts `kb:scroll-to-id` back on click. Active row gets the 2px accent border-left. | `iframeRef`, `hostSuffix` |
| `AtlasInspector` | Details of the chosen atlas dot in the shared side panel's look (`@kb/ui/SidePanel`): column beside the map, slot in the map-home panel (`inSlot`), bottom sheet on a phone. | `kb`, `doc?`, `onClear`, `inSlot?` |
| `CommentsPanel` | 360px review panel: file/chapter/section/selection comments, replies, open/resolved filter. | see below |
| `AnnotatorBridge` | Parent↔iframe postMessage relay for the in-page annotator (origin-validated). `forwardRef`. | see below |
| `StatusPill` | Bottom-right aggregated status across daemons; not mounted anywhere; the phone menu sheet shows `DaemonDetail` and desktop uses `chrome/DaemonStatus`. | (reads SSE) |
| `DaemonDetail` | Per-daemon rows and fleet metrics, shared by the `chrome/DaemonStatus` popover and `StatusPill`. | (reads SSE) |
| `search/SearchInput` | The field of `/search`; writes `q` after a short pause, at once on Enter. | `value`, `onChange`, `onEnter`, `onDown`, `phone` |
| `search/FoundPart` | One group of `/search`: heading, rows, what did not answer, the way to more; its `LatePart` is the one line of a group that was not here in time. The order and the rule that nothing moves are in `routes/search.tsx`, the kinds in `lib/searchParts.ts`. | `title`, `count`, `failed`, `missing`, `busy`, `onRetry`, `note`, `foot` |
| `search/ConversationCard`, `BoardCard`, `OpenCard` | The rows of `/search` that are no document: a conversation with its lines and its other ways (`sessions/FoundWays` for those about the same thing), a post, and what was pasted. | `talk` / `post` / `thing`, `query`, `nowMs`, `tabStop` |
| `search/FoundChoice` | One choice of `/search` (When, Project, Board): a button that says what is chosen, and its list. | `name`, `any`, `value`, `options`, `onPick`, `phone`, `note` |
| `sessions/HelperSaid` | The card "Said by helper X" on top of a session's page: a message of a helper that is only in that session's capture. | `sid`, `agent`, `turn`, `said`, `phone` |
| `search/SearchFilter` | What the Filter button of `/search` holds; the address is read once in `lib/searchFilters.ts`. | `kb`, `params`, `mode`, `noModel`, `sort`, `set`, `setMany` |
| `DaemonsManager` | Settings UI to add/remove daemon URLs; pings `/api/identity` before adding. | (reads/writes localStorage) |
| `@kb/ui/icons` | The shared SVG icon set (`ui/src/`). | — |

`CommentsPanelProps` (`components/CommentsPanel.tsx`, `CommentsPanelProps`):
`kb`, `artifactId`, `sourceRelative`, `file: ReviewFile`, `loading`, `error`,
`staleCommentIds: Set<string>`, `onAddComment`, `onAddReply`,
`onResolveComment`, `onUnresolveComment`, `onEditComment`, `onDeleteComment`,
`onDetachAttachment`, `onDetachReplyAttachment`, `onRequestFlash?`.

`AnnotatorBridgeProps` (`components/AnnotatorBridge.tsx`, `AnnotatorBridgeProps`):
`iframeRef`, `artifactId`, `kb`, `hostSuffix`, `annotateMode`,
`onComposeAnchor`, `onFocusComment(id)`, `onExitAnnotate`, `onSelection`,
`onSelectionClear`, `onSelectionPull?`.

## Hooks (`web/src/hooks/`)

| Hook | Signature → return | Talks to |
|---|---|---|
| `useDocs` | `(kb, query: DocsQueryParams, pageSize=200) → {rows, total, isLoading, hasMore, error, loadMore, refresh}` | `GET /docs` (paged, debounced, AbortController) |
| `useSearch` | `(q, mode, kb?) → {hits, ms, embedMs, cacheHit, loading, error}` | `GET /search` (150ms debounce) |
| `useWideSearch` | `({q, entered, reference, documents, conversations, memories, boards, terminals, except, kept, called, …}) → a part each: {state, rows, near, runs?, more, missing, retry}` | `GET /search?scope=all&holds=…&except=…`, `POST /sessions/find`, `POST /slates-search`, `POST /lookup` (after a 600 ms pause or Enter; not invalidated by SSE; `kept` is the project and time of the memories, `called` the projects that share the chosen name; pinned with `kb search` by `tests/fixtures/search-asks.json`) |
| `useSearchWords` | `({q, entered, on, kinds}) → {waiting, answer?}`: which word of a search is nowhere, and what could be meant | `POST /search/words`, only when the page Search has two rows or fewer (finite `staleTime`, no retry; a failure is not shown; pinned with `kb search` by `tests/fixtures/search-asks.json`) |
| `useReview` | `(kb, artifactId) → {file, loading, error, staleCommentIds, …}` — one mutation per action (`addComment`, `resolveComment`, `editComment`, …) plus `setVerdict` | `GET/POST /review/{id}` + `comments.updated`, `comment.anchor_stale/_resolved` SSE |
| `useReadingProgress` | `(kb?) → Map<id, {pct, isDone}>` — the furthest point and the state as the daemon answers them (`read_pct`, `read_state` on the caller's own open rows), never computed from the newest visit's scroll | `fetchHistory({kind:"open"})` + `history.recorded` SSE |
| `useReadMark` | `(kb, id, live) → {state, mark, toggle} \| null` — the read state of the open document and the one action on it; also binds `x`. Key `["readingProgress", kb, "doc", id]`. A mark is undone from its toast | `GET …/artifacts/{id}/reading?lite=true`, `PUT …/artifacts/{id}/mark` |
| `useLiveReading` | the percentage and summary of this session, from `kb:reading`; `furthestPct` in `lib/reading.ts` follows the daemon's `place_after_visit`, so the number on screen is the one the next answer gives | the frame's messages |
| `useStaleAnchors` | `() → {stale, loading, error, reload}` (oldest-first) | `GET /api/anchors/stale` + anchor SSE |
| `useMetrics` | `(enabled = false) → {requestsLastSec, requestsTotal, storageDepth, storageCapacity, routes[], lastTickAt}` | `metrics.tick` SSE |
| `useDaemonStatus` | `() → {phase, inFlight, openErrors, openComments, authSuspect, daemons[]}` | `sse.subscribe` (aggregated) |
| `useArtifactHost` | `useArtifactHostSuffix() → string`; `useIdentity() → Identity\|null` | `GET /api/identity` (cached) |
| `useUrl` | `() → {params: URLSearchParams, set(key, value\|null), navigate}` | React Router (URL state) |
| `useDocumentTitle` | `(title, opts?: {bare?: boolean}) → void` — the only writer of `document.title` (the Terminals hub and the terminal page route through it too). Sets `<title> · kb` (`kb` alone for an empty title); `{bare: true}` uses the title verbatim with no ` · kb` suffix (the terminal page's `<name> · <harness> — terminal` when the terminal has an automatic name, else `<harness> · <dir> — terminal`). Prefixed `(n) ` when the attention count is above zero. The count is `setAttentionCount` (sessions blocked on the operator, from live-status) plus `setExtraAttention` (terminals that finished a turn and were not opened since, from the terminal notify host); the same total drives the installed-app badge where the Badging API exists. Restores `kb` on unmount. | — |
| `usePillState` | `() → {side, collapsed, toggleSide, toggleCollapsed}` — no caller now | localStorage `kb:pill` |
| `useSlates` | `() → {slates, attention, updatedAt, loading, error, retry}` — the list, the boards and what asks for an answer share ONE `["slates"]` entry (the `useInbox` shape). `useSlatesAttention()` is the chip's single number: the questions addressed to the operator. | `GET /api/slates` + `slate.updated`/`slate.deleted` via the bridge |
| `useSlateBoard` | `(slug, topic?) → {board, loading, error}` — key `["slate", slug]` (`["slate", slug, topic]` when filtered), `staleTime: Infinity`. | `GET /api/slates/{slug}?view=board` |
| `useSlateHistory` | `(slug, enabled) → {rows, loading, error, retry}` — key `["slate", slug, "history"]`; `enabled` only while the drawer is open. | `GET /api/slates/{slug}/history` |
| `useSlatePost` | `(slug, {confirm, toastErr, toastInfo, onOpenHistory}) → (body, ctx?) => Promise<AppendResponse\|null>` — the ONE write, with the 409 friction (`slate-taken` → "post anyway" toast; `slate-live-author` → confirm + resend with `anyway`, except a supersede on a live take, which has no escape) and the `displaced`/`nudge` toasts. | `POST /api/slates/{slug}/posts` |

Most hooks use TanStack Query, invalidated by the SSE bridge in
`api/queryClient.ts`; only `useReview` (anchor events), `useStaleAnchors`,
`useMetrics` and `useDaemonStatus` subscribe directly.

## API layer (`web/src/api/`)

**`base.ts`** — `currentDaemonBase(): string` (default `""` =
same-origin) and `setDaemonBase(url)`. Fetchers read it on every call,
so a runtime daemon switch takes effect immediately.

**`slates.ts` + `slateTypes.ts`** (SL4) — the kb-slate/1 client, one file
per feature (the `inbox.ts` convention). `slateTypes.ts` is a HAND-MIRROR
of the design's §9 wire shapes and of `crates/kb-core/src/slate.rs`, field
for field including the serde attributes (`skip_serializing_if =
"Option::is_none"` ⇒ optional on the wire, a bare `Option<T>` ⇒ `T | null`
always present) — **replace it with `api/generated/*` once SL2's ts-rs
export lands.** `slates.ts` carries its own `slateGet`/`slateMutate` (the
`client.ts` pair is module-private) and its own `SlateApiError`, which
exposes the slate's RFC 7807 extension members: `.code` (prefers the
`code` member, falls back to the `detail` prefix — the exact ladder the CLI
reads) and `.holder`. Unlike `inbox.ts` these fetchers do NOT swallow
errors into an empty payload: the 409 friction is the whole point.

**`client.ts`** — fetchers + the core types. All errors are parsed from
RFC-7807 `application/problem+json` into readable `Error`s;
`isAbortError(e)` detects cancellations (hooks swallow those).

- *Types:* `Identity`, `KbSummary`, `DocSummary`, `DocsQueryParams`,
  `TagSummary`, `FolderNode`, `SearchHit`, `AtlasEdge`,
  `Comment`/`Reply`, `ReviewFile`.
- *Read:* `fetchIdentity`, `fetchKbs`, `fetchDocs`, `fetchDocsPage`
  (paginated envelope), `fetchDoc`, `fetchDocByPath` (path permalink),
  `fetchTags`, `fetchFolders`, `fetchAtlasEdges`, `fetchStaleAnchors`,
  `search`, `fetchReview` (404 → `null`).
- *Write (comments):* fine-grained mutations — `addComment`/`addReply`
  (return the created entity), `resolveComment`/`unresolveComment`,
  `resolveAll`/`unresolveAll`, `editComment`/`editReply`,
  `deleteComment`/`deleteReply`. Each sends a small delta to its own
  endpoint; the daemon owns the load → mutate → save under `review_lock`
  (no client `If-Match`). `emptyReview(kb, id)` builds a skeleton.
- *Write (other):* `recomputeAtlas`, `reclusterAtlas` (both 202 + `run`,
  completion via SSE).

**`history.ts`** — `recordOpen` → `{visit_id, scroll_y, reading?, place?}`,
`recordScroll` (404 → false), `recordReading`, `recordSearch`, `fetchHistory`.
Best-effort / observational: errors are logged and swallowed. `putReadMark`
(`reading.ts`) throws instead: a press that did nothing must say so.

**`prefs.ts`** — `Theme`/theme family/`Density` + `loadPrefs`/`savePrefs`/
`applyPrefs` (sets CSS vars + `data-theme`) + `patchSettingsDebounced`
(`PATCH /api/settings`, 500ms). Source of truth is `localStorage`
(`kb:prefs`); the daemon copy is in-memory in v0.1.

**`sse.ts`** — the `sse` singleton facade: per-tab listener registries +
status aggregation. The CONNECTIONS live behind `../sse/transport.ts`
(invariant #24): a SharedWorker (`../workers/sse.worker.ts`) hosting the
context-agnostic core (`../sse/core.ts`) holds ONE unfiltered
`/api/events` stream per daemon for ALL same-origin tabs — or the same
core runs inline in this tab (direct fallback; force with `?sse=direct`
or `localStorage["kb:sse:transport"]="direct"`, e.g. while iterating on
`sse/*` in dev, since HMR never reaches a running SharedWorker). Frames
are fetch-parsed (`../sse/stream.ts`), not EventSource, so every event
type is delivered generically. Reconnect backoff 1s→30s lives in the
core; the worker advances cursors, tabs mirror `kb:lid:<url>`.
- `sse.subscribe(fn) → unsubscribe` — aggregated `{phase, inFlight,
  openErrors, openComments, daemons[]}`.
- `sse.subscribeEvent(type, fn) → unsubscribe` — a specific event type;
  `fn(payload, daemonUrl)`.
- `sse.subscribeAll(fn) → unsubscribe` — every frame from every daemon
  (full `EventEnvelope`, incl. synthetic `lag`/`gap`) — the Live tab.
- `sse.start()` / `sse.stop()` / `sse.loadDaemonUrls()` /
  `sse.saveDaemonUrls(urls)` (persists + reconciles connections).
- `window.__KB_SSE__` — debug/e2e: `transport()` + `status()`.

## Lib (`web/src/lib/`)

| File | Provides |
|---|---|
| `sort.ts` | `SortKey`, `SortDir`, `GroupKey`, `defaultDir`, `sortComparator`, `groupByFolder` — client-side ordering of the gallery's docs. |
| `derive.ts` | Front-end derivations: `fnv1a`, `tagColor`, `pathToTags`, `tagsFor`, `isIndexPage`, `isNew`; it re-exports `relativeAge` from `lib/time.ts`. |
| `artifactHost.ts` | `deriveArtifactHostSuffix`, `artifactOrigin(id, suffix?)`, `isOriginOfArtifact(origin, id, kb, suffix?)` (the per-iframe postMessage check), `isArtifactOrigin(origin, suffix?)` (suffix-only: passes for every artifact iframe), `verifyAgainstIdentity`. |
| `artifactHref.ts` | `artifactHref(kb, rel, page?) → /a/<kb>/<rel>[?p=N]` — path permalink builder (per-segment encoded). |
| `time.ts` | `formatHistoryTime(unix, mode?)` — shared by `HistoryTimeline` (FloatingPill consumer retired in v0.12 X1 finish). |
| `slateGlyphs.ts` | PURE icon/colour map for the slate board: `KIND_GLYPHS`, `STATE_GLYPHS`, `glyphForKind`, `glyphForLiveness`, `colorForKind`, `ageStep`, `authorChip`. Every kind and state has an icon name (drawn by `SlateIcon`) **and** a word (nothing is conveyed by icon or colour alone) and every colour is a `tokens.css` custom-property NAME, never a literal. |
| `slateLanes.ts` | PURE layout engine for the board: `orderCards` (pinned → marks desc → newest, the digest's own order, implemented once), `columnsOf`, `lanesOf`, `nowRows`, `warnRows`, `readingOrder`, `moveCursor`, and `attentionCount`/`totalAttention`/`orderSlates`. The five columns are a VIEW over the projection's seven sections — section membership is never re-derived from `kind`. |

## Routes (`web/src/routes/`)

| Route | Component | Notes |
|---|---|---|
| `/` | `Gallery` (`gallery.tsx`) | Six views (press/grid/list/atlas/history/canvas); filters/sort/group; virtualized; `useDocs` + `useReadingProgress`. |
| `/a/:kb/*` | `Detail` (`detail.tsx`) | Splat = source-relative path → `fetchDocByPath`. Iframes the artifact at `<id>.artifacts.<suffix>`; `AnnotatorBridge` + `useReview` + scroll postMessage. |
| `/settings` | `Settings` (`settings.tsx`) | Theme/accent/density + `DaemonsManager`. |
| `/anchors` | `AnchorsRoute` (`anchors.tsx`) | `useStaleAnchors`, grouped by (kb, artifact). `/stale-anchors` redirects to `?filter=stale`. |
| `/slates` | `SlatesRoute` (`slates.tsx`) | `useSlates`, ranked by `attentionCount`, closed last. |
| `/slates/:slug` | `SlateBoardRoute` (`slateBoard.tsx`) | NOW band + five `role="region"` columns + swimlanes; `?topic=`/`?older=1`/`?history=1`/`?post=` are the state (URL, never a second home); history state carries `from` (the back arrow) and `postShown` (`?post=` is revealed once per entry). Owns its OWN window keydown listener for `j/k/Enter/m/x/e/p/c/t/h` — registered `scope: "slates"` (doc-only) in `lib/keymap.ts`, NOT dispatched by `HotkeyRoot`, because a global `j`/`k`/`m`/`p` would also fire `useRovingCursor` and the marks handler. `g b` (global) opens `/slates`. |
| `/sessions`, `/day` | `WorklogRoute` (`worklog.tsx`) | An address of an earlier page is read by `movedAddress` (`lib/sessionsUrl.ts`) and replaced; `sessionsUrl` is the one builder. `useDay` (`["changes","day",since,until,project]`, reached by the `["changes"]` invalidation, also finite-stale) reads all projects once and a chosen one is taken from that answer; only a project the answer was cut before is asked for by name. `useDayPlan` (`["term","who-used","day",since,until]`) is for one day and admitted callers. Every rule and word is in `lib/day.ts`: the two ends of a local day (23 to 25 hours, never `+ 86400`), the sums, the Markdown. `components/worklog/WorklogGroup.tsx` draws one project, `WorklogAside.tsx` what is said of now, `useWorklogSearch.ts` + `WorklogFound.tsx` the search (its words and answer live in module memory by history entry, never in an address, a cache or storage). `useRowRoving` gives the rows one Tab stop; one window listener owns `[` and `]` (scope `sessions` in `lib/keymap.ts`). For a caller without terminals `ElsewhereGroup` stands on top with the id `running-elsewhere`. |
| `/guests` | `GuestsRoute` (`guests.tsx`) | Only linked when `useIdentity()?.guest?.enabled`; `useGuest` (`["guest","overview"]`, SSE `guest.updated`, 30 s poll, re-read on entry and on window focus; a failed re-read keeps the board on screen and says so) + `useGuestFeed` (`["guestlog",…]`, `useInfiniteQuery`, deliberately outside `["guest"]`: no `guest.updated` event and no timer re-reads it, only the bridge's whole-cache invalidation after a gap in the event stream or a daemon restart does) + `useGuestActions` (pause/resume, invalidates `["guest"]`; the two verbs of one subject are one busy slot, and a Resume that replaces a Pause stays disabled for a second). Cards keep the order they had when the page opened. Guest text goes through `GuestText` (`cleanText`), never Markdown. **GSPA2 (drops):** `useGuestPendingDrops` / `useGuestDropDetail` / `useGuestDecidedDrops` (`useGuestDrops.ts`) live under `["guest","drops",…]` so `guest.updated` refreshes them; reads carry `X-Kb-Intent: guest`. Nothing moves under the pointer: `DropsWaiting` keeps an append-only id order for the visit (`keepDropOrder`), `DropPanel` keeps the first answer of the open drop and shows "This drop changed" with a Reload control when the hash differs, `DropsDecided` freezes its list with `mergeFrozen` and counts newer ones. Mutations ride `useGuestActions.run` with the subjects `promote:<id>` (Reject uses it too: one slot per drop, so a Reject and a Promote of the same drop never run together) and `restore:<id>`; the guard is an in-flight ref, not the disabled button, so two taps in one frame send one request. What a row says follows the daemon's list (`standingMarks`): the "rejected" line in Waiting and the "waiting for you again" line in Decided stand until the list has been seen without the drop, and are forgotten once it holds the drop again. Decided reads further pages by itself (at most five) while the pages so far hold no decided drop. Server sentences go through `cleanText` in `guestRefusalCaption` and the hooks. The Preview is the only Markdown render, in `components/guests/preview/` (`PreviewPane` refuses a text over 64 KiB, 2,000 lines or 200 nesting markers on a line, and catches a renderer that throws; `keepNeededProperties` drops every element property that is not `href`, `src`, `alt`, `checked`, `type` or `align`), and the doors and the `/inbox` section read only `pending_drops` from the overview (`useGuestPendingCount`), mounted only with the tier on. |

## Conventions

**Daemon base URL.** Read via `currentDaemonBase()`; never hardcode.
`setDaemonBase()` switches at runtime (multi-daemon).

**Artifact iframe + trust boundary.** The iframe origin is
`artifactOrigin(id, suffix)`; the suffix comes from
`useArtifactHostSuffix()` (daemon's `/api/identity`, falling back to a
`window.location` heuristic). The iframe
origin is kb-qualified (`{kb}--{id}`). Gate every inbound postMessage with
`isOriginOfArtifact(e.origin, id, kb, suffix)`; `isArtifactOrigin` only says
"some artifact" and must not attribute a message to a pane. Outbound
messages: `cm:mode`, `cm:flash`, `cm:emphasize`, `cm:refresh`,
`cm:selection-query`, `kb:scroll-to`, `kb:scroll-to-id`, `kb:coderefs` (the
citation doors, OL IDEA6; the runtime opens a door itself, nothing comes
back), `kb:read`, `kb:reading-seed`. Inbound: `cm:probe`, `cm:focus`,
`cm:compose`, `cm:exit-annotate`, `cm:selection`, `cm:selection-clear`,
`cm:selection-pull`, `open-artifact`, `pm:page`, `kb-probe`, `kb:scroll`,
`kb:toc`, `kb:section`, `kb:link-hover`, `kb:link-clear`, `kb:link-open`,
`kb:key`, `kb:reading`, `kb:resumed`.

**Continue at the place.** `history/open` answers `place`, where the person
stopped in the web app or on the reader. Once the frame has sent its headings
(`kb:toc`), `ArtifactPane` posts `kb:scroll-to-id` with `resume: true` for
`place.section_id`. The frame ignores that when the reader has already scrolled
or the section is on the first half screen, and answers `kb:resumed` only when
the page moved; the pane then offers "From the start" (`kb:scroll-to` with
`y: 0`). Every more specific wish wins over the place: `?sec=`, `?turn=`, a
return along the reading flow, a scroll offset to restore. A document that is
read and whose place is its last section, or at 95% or more, opens at the start.
`kb:reading` carries `reached_end`: the end of the document was in view after
scrolling there, or, where nothing was scrolled (a document of one screen),
after half the reading time, at most 20 s. Opening a one-screen document
therefore does not make it read.

**SSE.** Never open `EventSource` or stream `/api/events` from tab code —
use the `sse` singleton (invariant #24: the SharedWorker owns the
connections; a tab-opened stream re-introduces per-tab connection
multiplication against the browser's 6-per-host pool). `subscribe` for
aggregated status, `subscribeEvent(type, fn)` for a specific event,
`subscribeAll(fn)` for the firehose; all return an unsubscribe to call
on cleanup.

**URL state.** Gallery filters live in the URL via `useUrl()`
(`?kb`, `?view`, `?tags`, `?caps`, `?since`, `?folder`, `?index`,
`?sort`, `?dir`, `?group`); `set(key, value)` preserves the others with
`replace: true`. Detail uses `/a/:kb/*` + optional `?p=` for multi-page.

**Errors.** Daemon errors are RFC-7807 problem+json; `client.ts`
surfaces them as readable `Error`s. Comment mutations are fine-grained
deltas serialised server-side under `review_lock` (no client `If-Match`);
`useReview` applies them optimistically and refetches to resync if a
request fails.

**localStorage keys:** `kb-term-draft:<terminal> <field>` (text typed in a
terminal's side panel and not sent: queue, notes, memory, file and board answer;
unencrypted, dropped after 14 days, when sent, or with its terminal), `kb:prefs`, `kb:pill`, `kb:siblings`,
`kb:daemons`, `kb:lid:<url>`, `kb:registers`. Some operator text is also
stored in this browser, unencrypted: phone composer drafts
(`kb.term.draft.<id>`, dropped after 24 h), and conversation notes and
bookmarks (`kb-term-conv-notes:<sid>`, `kb-term-conv-bookmarks:<sid>`).
The same holds for unsent comments and answers and for the slate composer's text
(`kb-draft/1:…`, dropped after seven days). `kb:inbox:seen` is the time of the
newest comment the inbox has shown. `kb:nav.terminals` says whether the menu
had the Terminals door the last time, and `kb:lists.last` holds the two ids of
the reading list used last.
`kb-term-conv-order` is the order of the terminal's Conversation tab (`oldest`;
absent, the newest turn is on top).
Comments and history live on the daemon. The key list here is not complete.

## Where things connect

- New gallery filter → add the param in `useUrl` usage + `library/FilterPanel`, name it in `library/ActiveFilters`,
  thread it into `DocsQueryParams`/`fetchDocsPage`.
- New artifact field → extend `DocSummary` (`client.ts`) and, if
  derivable client-side, `derive.ts`.
- New SSE-driven UI → `sse.subscribeEvent("<type>", …)` inside a hook
  that owns its subscription; see `useMetrics`/`useStaleAnchors`.
- New slate affordance → the projection already carries the field. Render
  it from `lib/slateGlyphs.ts` (a glyph AND a word) or `lib/slateLanes.ts`
  (position); never add a second classifier that re-derives a section from
  `kind`, and never add a fact the CLI digest cannot print.
- New slate mutation → there isn't one. Every board action is an append of
  one of the twelve kinds through `appendSlatePost`; `drop`/`mark`/`done`/
  `answer` are ordinary posts carrying `re`, and an edit is a post carrying
  `supersedes`. There is no in-place rewrite route to reach for.

**The sketch frame (`kb-sketch/1`).** `components/slate/Sketch.tsx` mounts
`<iframe sandbox="allow-scripts" src="/sketch.html">` — no
`allow-same-origin`, so the frame has an opaque origin: no cookies, no
storage, no parent DOM. Handshake: frame → parent `{type:"kb-sketch/1",
ready:true}`, parent → frame `{type:"kb-sketch/1", source}`, frame → parent
`{type:"kb-sketch/1", height}` (capped at 480 px). `targetOrigin` is `"*"`
because an opaque origin has no literal string to name; the parent
authenticates instead by OBJECT IDENTITY — `event.source ===
iframe.contentWindow`, a window reference no other document can forge.
`src/sketch/renderer.ts` is the only module in the repo that runs mermaid
(`securityLevel: "stricter"`, `startOnLoad: false`; its labels are svg text,
never HTML), and it runs inside that frame, so the SPA never executes it and the
"no `rehype-raw`, no raw-HTML sink" posture of `CommentBody.tsx` is intact.

Mermaid is loaded once per page, not once per diagram. Frames with an opaque
origin cannot share a module, so `components/slate/sketchRenderer.ts` keeps one
extra, hidden frame of the same document (`/sketch.html#renderer`, the same
sandbox) and only that one runs mermaid. A diagram's own frame asks for a
renderer (`{want}`, answered `{renderer: true}`, after which it says `ready`),
sends `{draw, source, theme, width}` and gets `{drawn, svg | error}` back
through its parent, which passes the text on without parsing it. Diagrams of one
page therefore share a renderer, one job at a time, and the frame is replaceable:
one that is not ready within `RENDERER_START_MS`, or does not answer a job within
`DRAW_DEADLINE_MS`, is discarded, the diagrams it failed say so, and the next job
gets a new frame. It goes away with the last diagram on the page.

`CommentBody` gains an opt-in `sketchSeq?: number` prop that turns on the
` ```mermaid ` interception; absent (every pre-SL4 call site) the output is
byte-identical.

**The frame asks the network for nothing.** A request from an opaque origin
carries no cookies, so an authentication proxy in front of the daemon answers it
with its login page; the browser does not cache its answers either. The frame's
own document is the exception: the browser requests it on behalf of the page
around it, cookies included. So the document is complete (`inlineSketch` in
`vite.config.ts` puts the script into `dist/sketch.html` and fails the build when
that script needs a second file), and mermaid comes from the page: the renderer
frame says `{load: true}`, `sketchRenderer.ts` fetches mermaid's own
self-contained build (`mermaid/dist/mermaid.min.js?url`, a hashed file under
`/assets/`) and posts its text as `{code}`, the frame runs it and says `ready`.
The page only ever holds that text and never runs it. A drawing cannot ask for
anything either: `src/sketch/main.ts` takes the address from every link and image
of the svg before it shows it, except a picture that is a `data:` address in the
source. `/assets/` needs no CORS header for any of this, and has none.
The Conversation view draws ` ```mermaid ` fences through the same frame and
falls back to the fence's source when the frame does not load.

## web-code: why the review diff highlights per file, not per page

The review diff paints each file section through `useDiffHighlights`
(`web-code/src/hooks/useDiffHighlights.ts`), whose snippet fallback calls
`useHighlight` and so makes its own `POST /api/highlight/batch`. A page of N
files whose stored spans are unavailable (new files, unindexed blobs,
pseudo-files) therefore makes up to N small batch requests, not one. This was
considered (X2 A10.f4) and deliberately NOT lifted into one page-level request:

- The common path makes NO highlight request at all. Stored spans ride the
  `useFile` read the reader already caches (`["file", repo, path, ref]`), so
  the fallback only fires for the files that lack them.
- Sections mount lazily (`useInViewOnce`): a page-level batch would have to
  paint off-screen files too, turning "highlight what the reviewer scrolls to"
  into "highlight the whole patchset up front" -- the 64-item / 1 MiB batch
  ceilings in `highlight.rs` would then split a large review into several
  requests anyway, and the first paint would wait on the slowest file.
- Three consumers (the review-diff route, the review-file list item, the
  interdiff panel) each own a different loading and error shape; sharing one
  hook would need a provider that outlives the sections and a per-file
  "pending vs plain" state, a larger change than a stabilisation unit can
  verify without a build.

Duplicate snippets are already collapsed: `uniqueHighlightItems` keys on
(lang, text), and the query key is the unique list, so identical text across
sections is one cache entry. Revisit if a profile shows the per-file requests
(not the file reads) dominating a large review.

## ui/: the shared source directory

`ui/src/` (repo root) holds code shared by `web/` and `web-code/`. It is a
plain source directory with no `package.json` or lockfile: each app reaches it
through `@kb/ui/*` (tsconfig `paths` plus a Vite/vitest `resolve.alias`), and
pins `react` / `react-dom` to its own `node_modules` (tsconfig `paths`,
`resolve.dedupe`) so the same files run under React 18.3 and 19.3. Tests sit
beside the source as `*.test.ts(x)`; both apps' `vitest.config.ts` include
`../ui/src/**`, so each file is tested once per app. See `ui/README.md`.

### The Spine at 861-1280 px (FUSPINE)

The Spine is one 44px row at every width, and between the mobile breakpoint
(860px) and 1280px it must fit its window: the bar's right edge stays inside the
viewport and the page never scrolls sideways. The search slot is the flexible
one (floor 6rem, ellipsized) and the scope crumbs ellipsize (floor 4rem). Each
app then collapses labels to icons rather than dropping an action: at 1200px
and below kb's doors and kb-code's doors and trail label go icon-only (the
label stays in the accessibility tree and as the link's `title`), and kb's
blocked chip keeps only its icon at 1000px and below. Nothing wraps to a second
row (`ui/chrome-budget.json` still holds). The Playwright specs
`tests/e2e/zzz-spine-fit.spec.ts` and `web-code/e2e/spine-fit.spec.ts` measure
the bar at 1024, 900, 1100 and 1280px.

### Shared tokens and the type ramp

`ui/src/tokens.css` is the one home of the type ramp, spacing steps, radii, the
z-ladder and motion. Both apps `@import "@kb/ui/tokens.css"` at the top of
their own `tokens.css`; palettes, fonts, densities and app-specific heights
stay in the app files. `ui/src/tokens.test.ts` fails if either app redeclares
a token the shared file owns (kb's density-scaled `--pad-*` steps are the one
recorded exception). Components use `var(--fs-*)`, never a font-size literal.

| Token | Comfortable | Compact (`[data-density="compact"]`) |
|---|---|---|
| `--fs-xs` | 12px | 12px (caption floor) |
| `--fs-sm` | 13px | 12px |
| `--fs-md` | 14px | 13px |
| `--fs-lg` | 15px | 14px |
| `--fs-xl` (serif display at card scale) | 17px | 16px |
| `--fs-title` | 20px | 18px |
| `--fs-hero` | 28px | 24px |
| `--fs-body` (HTML base where an app opts in) | 15px | 14px (body floor) |

Line heights: `--lh-body` 1.5, `--lh-tight` 1.3. Radii: `--radius-sm/md/lg/pill`
4 / 8 / 14 / 999px. Motion: `--dur-fast` 100ms, `--dur-base` 160ms, `--ease`.
z-ladder: bar 5, popover 20, popover-hi 30, float 35, scrim 40, drawer 41,
hint 50, modal 100, top 1000.

kb was re-based onto this ramp by `ui/scripts/codemod-type.mjs` (OL F3); the
rewrite list is in `ui/scripts/codemod-type.report.md`. A deliberate literal is
written `/* kb-literal: <reason> */` on the same line.

### Text colours: 4.5:1 everywhere

Every token that paints text is at least 4.5:1 on every ground text stands on:
the five surfaces, the diff tints and `--accent-bg` (a selected row), in every
theme. The three inks also keep an order you can see:

| Token | Floor | For |
|---|---|---|
| `--ink` | 5.8:1 | what is read |
| `--ink-mute` | 5.1:1 | secondary text |
| `--ink-dim` | 4.5:1 | small counts, paths, captions |
| `--ink-faint` | none | rules and disabled glyphs, never text |

- `ui/src/themes/derive.ts` moves an ink that falls short, in lightness only.
  `node ui/scripts/theme-lint.mjs` fails below the floors, and
  `ui/src/themes/ink.contrast.test.ts` measures every theme and holds kb-code's
  own `tokens.css` to the registry's `kbc-*` values.
- On `--accent-bg` write `--accent-soft` or an ink. `--accent-fg` is only for a
  solid `--accent`.
- `opacity` on text takes contrast away again. Use a quieter ink.
- A colour that belongs to a tag or a session is too pale to be text. Draw dots
  and stripes with it, and write text with `hueInk(color)` (`@kb/ui/hueInk`):
  the same hue, at a lightness that reads in the current theme.

### Pieces for lists

- `@kb/ui/LoadingRows`: empty rows of the final height, so nothing jumps when
  the list arrives. Bars and words come after 150 ms; nothing moves.
- `@kb/ui/rowKeys`: `rovingStop` and `rovingIndex` make a long list one tab stop
  with the arrow keys, Home and End inside. The caller moves the focus.
- `@kb/ui/tellApart`: for names that start alike, the first hint (folder,
  branch, time) that no other row with the same start has; null where the name
  is enough.

### Frontend gates (OL F10)

Four gates fail CI when the interface drifts. Each is two-way: going over the
frozen number is a regression, and going under it fails too, so a reduction is
locked in by the PR that makes it. **Lower the baseline in the same PR.**

- **Literal ratchet** — `node ui/scripts/ratchet.mjs <appdir>` counts
  `fontSizeLiterals`, `hexLiterals`, `zIndexLiterals`, `legacyAliases` and
  `kbLiteralOptOuts` over `<app>/src` (generated themes, any `tokens.css`,
  `api/generated/` and test files excluded) and compares them with
  `<app>/ratchet.json`. To lower a baseline after removing literals, run
  `node ui/scripts/ratchet.mjs web --write` (or `web-code`) and commit the
  json. A deliberate literal carries `kb-literal: <reason>` on its line and is
  counted under `kbLiteralOptOuts`. Runs in `web-unit` and `code-spa`.
- **css-vars lint** — `node ui/scripts/css-undefined-vars.mjs <appdir>` fails on
  any `var(--x)` in `<app>/src` or `ui/src` that nothing declares, even when it carries a fallback (LINT1: a literal
  fallback hides a made-up token; a name declared in CSS or assigned from TS
  keeps its fallback). Fixtures: `ui/scripts/css-undefined-vars.test.mjs`. An optional
  `<app>/scripts/ci/css-vars-allowlist.txt` (one `--name` per line) grandfathers
  names; an entry that no longer matches a reference fails, so it only shrinks.
- **Chrome budget** — `ui/chrome-budget.json` holds the pixels of fixed/sticky
  chrome on the top edge: kb gallery, kb-code home and reader. The Playwright
  specs `tests/e2e/spa-chrome-budget.spec.ts` and
  `web-code/e2e/chrome-budget.spec.ts` measure the union of the rects of every
  fixed or sticky element touching the top edge (elements taller than half the
  viewport are skipped; a non-sticky band such as kb's context line is not counted) and fail above the budget or more than 4px below it.
  The spec logs `chrome-budget: <app>.<route> measured=N budget=M`; read the new
  `N` from the CI log when lowering.
- **Nav count** — `ui/nav-budget.json` holds the number of primary nav items per
  app; `navItems.budget.test.ts` in each app asserts equality.
