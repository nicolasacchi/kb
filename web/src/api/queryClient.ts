// TanStack Query foundation (server-state migration, post-v0.17).
//
// Cache philosophy: this SPA is SSE-driven — the daemon announces every
// server-state change (artifact.indexed, comments.updated, note.*, …)
// and the Last-Event-ID resume + gap/resync path covers lost windows.
// Data is therefore fresh until an event says otherwise:
//
//   staleTime: Infinity     no time-based refetching, ever
//   refetchOnWindowFocus /  off — SSE owns invalidation ("reconnect"
//     refetchOnReconnect    here is the BROWSER network event; the SSE
//                           drop path is sse.ts's gap → resync)
//   retry once, 5xx only    a 4xx ApiError stays bad; one quick retry
//                           absorbs daemon-restart blips
//
// The bridge below maps SSE events onto query invalidations in ONE
// place — it replaces the per-hook subscribe-and-refetch wiring as
// hooks migrate onto useQuery. Invalidating a key nobody holds is a
// no-op, so the bridge is safe to run from day one.
//
// Two rules keep one event from costing more than it changed. An event that
// names its session, corpus or slate reaches only the entries of that session,
// corpus or slate (`eventScope.ts`). And a HIDDEN tab fetches nothing: it marks
// what changed and refetches the mounted part once when it is visible again
// (`eventRefresh.ts`, which also names the two reads exempt from this).

import { notifyManager, QueryClient, type Query } from "@tanstack/react-query";
import { ApiError, fetchIdentity } from "./client";
import { knownIdentity } from "../hooks/useArtifactHost";
import { BURST_COOLDOWN_MS, invalidateFromEvent, makeBurstGate } from "./eventRefresh";
import {
  addChurn,
  cardFollowsState,
  cardNamesSlate,
  churnNamesArtifact,
  churnReachesFolder,
  churnReachesSearch,
  emptyChurn,
  hasReadFacet,
  isSessionLens,
  sameSession,
  sessionReadAged,
  showsRecallStats,
  type DocChurn,
} from "./eventScope";
import { SESSION_NAME_READS } from "./sessionName";
import { sse } from "./sse";
import type { TermRow } from "./terms";
import { patchQuery } from "../lib/patchQuery";
import { onReviewMutation } from "./reviewIntent";

// Flush cache notifications SYNCHRONOUSLY instead of the default
// microtask deferral. An optimistic setQueryData inside a click handler
// must re-render within that event's React batch — exactly like the
// setState it replaced — or controlled inputs flicker through a
// stale-DOM window (react-markdown's checkbox re-create made this
// observable: the clicked node was replaced a microtask later and
// probes caught the old, un-flipped one). React 18 auto-batches sync
// setState everywhere, so this costs no extra renders.
notifyManager.setScheduler((cb) => cb());

export const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: Infinity,
      refetchOnWindowFocus: false,
      refetchOnReconnect: false,
      retry: (failureCount, error) => {
        if (error instanceof ApiError && error.status < 500) return false;
        return failureCount < 1;
      },
    },
  },
});

// --- query-key conventions --------------------------------------------
//
// The contract every migrated hook follows (invalidation matches by
// key PREFIX, so ["docs", kb] hits every paged/filtered variant):
//
//   ["docs", kb, ...params]        gallery / folder row sets (a `history.
//                                  recorded` OPEN also invalidates those
//                                  whose params.read is set — OL IDEA2).
//                                  Rows carry backlink counts, which any other
//                                  document can move, so churn reaches every
//                                  one of them; the more pages are loaded, the
//                                  longer the wait between two refetches.
//   ["docs", kb, "siblings", dir]  the reader's slim folder listing (no
//                                  backlink counts): refreshed only when a
//                                  changed document lies in that folder
//   ["doc", kb, relPath]           single artifact by path
//   ["doc", kb, "by-id", id]       link-flow — an artifact resolved by ID
//                                  (`api/artifactLookup.ts`: an artifact-
//                                  subdomain link names an id but no kb, so
//                                  the fetcher walks pane-kb-first and
//                                  returns `{kb, doc}`). Deliberately under
//                                  the SAME ["doc", kb] prefix, so the
//                                  existing artifact.* invalidation covers it
//                                  with no new plumbing.
//   ["review", kb, artifactId]     kb-comments document. A write of private
//                                  comments alone has no event, so the
//                                  comments panel also reads it when it opens
//   ["edges", kb]                  corpus-wide link-edge list (reader rail)
//   ["proposals", ...params]       W2.15b — the tribal-knowledge proposal
//                                  inbox (`GET /api/proposals?kb=`), fleet-
//                                  wide unless scoped. Bridged directly
//                                  (not burst-gated — proposal.* is a
//                                  one-write-per-human-action rate, same
//                                  shape as board.updated below)
//   ["client-errors"]              BPH-B2 -- the daemon's in-memory ring of
//                                  browser error reports (`GET /api/client-
//                                  errors`, Settings -> Overview line).
//                                  Bridged on `spa.error`, which fires only
//                                  on a NEW fingerprint or a count step
//                                  (never per post), so a direct
//                                  invalidation is enough
//   ["inbox"]                      fleet-wide open-comments inbox (Z4)
//   ["inbox", kb]                  W2.5 — kb-scoped comment-mass aggregation
//                                  for the Front page view (`fetchInbox({kb})`,
//                                  FrontPage.tsx); a DISTINCT cache entry from
//                                  the fleet-wide ["inbox"] above (same
//                                  fetcher, kb-scoped call), but TanStack
//                                  invalidates by key PREFIX, so the existing
//                                  `comments.updated` burst-gated
//                                  invalidate(["inbox"]) below already
//                                  refreshes this variant too — no bridge
//                                  change needed
//   ["review-notes", ...filters]   v0.40 TN — the private-note browser
//                                  (`GET /api/review-notes?kb=&tag=&tag=&q=
//                                  &status=`). A comment mutation is the
//                                  ONLY thing that moves it, and it already
//                                  arrives on `comments.updated` (the
//                                  `verdict` precedent — no new SSE kind),
//                                  so the handler below prefix-invalidates
//                                  it. A tag or private flag edit is a comment
//                                  mutation like any other.
//   ["notes"]                      notes store (daemon-wide)
//   ["lists"]                      reading-list index (cross-kb)
//   ["list", kb, listId]           one list's detail (ordered entries)
//   ["board", kb, listId]          W2.4 — one list's JSON Canvas geometry
//                                  sidecar (`GET /api/kb/{kb}/boards/
//                                  {listId}/canvas`). Bridged directly
//                                  (not burst-gated — one `board.updated`
//                                  per debounced drag-end PUT, already
//                                  throttled client-side)
//   ["anchors"]                    corkboard (daemon-wide)
//   ["guest", "overview"]          GSPA1 — the Guests board's one read
//                                  (`GET /api/guest`, `useGuest`): bridged by
//                                  `guest.updated` (prefix ["guest"]), plus a
//                                  slow re-read while the board is open and a
//                                  re-read on entry and on window focus,
//                                  because a key's last call is not an event.
//                                  The /guests page reads it, and so do the
//                                  doors and the /inbox section, for the
//                                  `pending_drops` count only
//                                  (`useGuestPendingCount`), and only while
//                                  the tier is on
//   ["guest", "drops", ...]        GSPA2 — the drops, under the same prefix
//                                  so the one `guest.updated` arm re-reads
//                                  them: ["guest","drops","pending"] (every
//                                  pending drop, cursor followed),
//                                  ["guest","drops","detail",id] (the open
//                                  drop, `gcTime: 0`) and
//                                  ["guest","drops","decided"] (the Decided
//                                  feed, `gcTime: 0`, read only while that
//                                  block is open). What is drawn from them is
//                                  frozen by the components, never here.
//                                  Guarded by `guests.drops.dom.test.tsx`.
//   ["memories", ...params]        recall results. A session capture is not a
//                                  memory: it moves only the session lens
//                                  (`{sessionId}`) and, once the recall ledger
//                                  is written (session.memory_recalls), the
//                                  entries that show recall counts
//   ["memories", "links", kb, id]  who gets one memory, for its window; `staleTime`
//                                  and `gcTime` 0, so each opening reads it
//   ["memories", "from", kb, id]   CT-A1 (U3 parse-back) — every memory
//                                  highlighted FROM artifact {kb}/{id}
//                                  (`GET …/docs/{id}/memories-from`,
//                                  `hooks/useMemoriesFrom.ts`). Nested under
//                                  the ["memories"] prefix so a NEW
//                                  highlight (memory.ingested, already
//                                  bridged below) refreshes this for free —
//                                  no bridge change needed.
//   ["sessions", "list", ...params] session list. `useSessions` owns its
//                                   refetch (see "Deliberately NOT bridged"
//                                   below); the bridge only marks it stale
//   ["session-folders"], ["artifact-sessions", kb, id], ["why", kb, rel]
//                                   aggregates over every capture. Bridged on
//                                   session.captured / session.deleted behind
//                                   one burst gate
//   ["sessions", "replay", sid, artifactId] W3.R-c — one captured session's
//                                   `session-replay/1` timeline
//                                   (`GET /api/sessions/{sid}/replay`,
//                                   `hooks/useSessionReplay.ts`). Plain
//                                   useQuery, staleTime Infinity, NO SSE
//                                   subscription of its own (#24): the
//                                   replay reader is pull-only (the operator
//                                   scrubs; there is no autoplay/timer), and
//                                   a finished session's transcript is
//                                   frozen. A capture of the same session
//                                   marks it stale (with the outline, picture
//                                   and knowledge reads, `CAPTURE_AT_REST`
//                                   below); nothing refetches under a reader.
//                                   The artifactId slot is the
//                                   server-side `?artifact=` window, a
//                                   genuinely different response, hence its
//                                   own entry
//   ["sessions", "live"]            LSC-4 — the live-sessions cockpit read
//                                   (`GET /api/sessions/live-status`,
//                                   `hooks/useLiveSessions.ts`, the FIFTH
//                                   documented #23 exception). Finite
//                                   staleTime + a ~10s refetchInterval (an
//                                   elapsed-timer display is a CLIENT
//                                   concern, `useNowTick` — never a reason to
//                                   poll faster) PLUS a direct invalidation
//                                   on `session.state` below: that kind
//                                   fires ONLY on an actual derived-state
//                                   TRANSITION (never per beat — LSC-2's
//                                   server doc), so it's exactly as low-rate
//                                   as board.updated/proposal.* above and
//                                   needs no burst gate. One more read each
//                                   time the page gets the focus or is visible
//                                   again. `lib/answeredHere.ts` takes a
//                                   question off the cached rows when it was
//                                   answered on this page; the next read that
//                                   began 2.5 s later decides. session.captured
//                                   leaves it alone: the turn end that produced
//                                   the capture already fired session.state,
//                                   and the poll covers the rest.
//   ["terms"]                        T14 — kb-term sessions list
//                                   (`GET /api/terms`,
//                                   `terminal/useTerms.ts`). The next
//                                   documented #23 exception: finite
//                                   staleTime (15 s) plus direct
//                                   invalidation on
//                                   `term.created|term.ended|term.state`,
//                                   which fire only on a lifecycle/state
//                                   CHANGE (low rate, #24), `blocked` and
//                                   `state` of a row put in from
//                                   `session.state` (no request; a live row
//                                   still wins, `terminal/asks.ts`), one refetch when
//                                   the tab is visible again
//                                   (refetchOnWindowFocus, only if older
//                                   than staleTime), one debounced
//                                   invalidation per grid-change frame an
//                                   open panel sees, and ONE settling read
//                                   3 s after a read that first reports a
//                                   live terminal stale (a missed 2 s probe
//                                   is held back for that one read, so it
//                                   must be confirmed or cleared; never a
//                                   poll: a held read schedules exactly
//                                   one; that read may hold a DIFFERENT
//                                   terminal and schedule one more, at most
//                                   three held reads in a row; only a FAILED
//                                   settling read is tried once more). Terminal BYTES
//                                   never enter TanStack: the per-panel
//                                   WebSocket is outside the SharedWorker
//                                   (#24 carve-out).
//   ["groups"]                     the named groups of terminals (`GET
//                                   /api/groups`, `terminal/groups/`): one
//                                   change event, `groups.changed`. Which
//                                   group a terminal is in, and who put it
//                                   there, are fields of the `["terms"]` rows,
//                                   so the same event re-lists those. Their
//                                   own order is too: `term.order`
//   ["group-sessions", id, project]  the saved sessions of one group in the
//                                   Worklog. Rows must not move while they are
//                                   read, so its one event is `session.named`
//                                   (a name changes, no row does). Finite
//                                   staleTime (30 s), and a move made in this tab
//   ["session-name", sid]          the name a person gave a session, read by the
//                                   small window that changes it
//                                   (`components/RenameSession.tsx`) each time it
//                                   opens and never kept: `gcTime: 0`, no SSE tie
//   ["term", "memory"]             BPH-S3 — the pause feature's pressure facts and
//                                   "Next to pause" queue (`GET /api/terms/memory`,
//                                   `terminal/pause/usePause.ts`). Finite
//                                   staleTime (30 s), a slow 30 s poll ONLY while
//                                   the hub's strip is mounted, plus direct
//                                   invalidation on `term.memory` (change-only,
//                                   never per sample) and `term.pause`. Paused
//                                   rows ride `["terms"]`, which `term.pause`
//                                   and `term.ended` (now carrying reason and by)
//                                   already re-list. No new stream (#24).
//   ["term", "typed", ...ids]      whether each agent's input box holds text
//                                   (`GET /api/terms/typed`,
//                                   `terminal/restart/BeforeOff.tsx`). No event
//                                   says that somebody typed: read when the page
//                                   opens and every 10 s while it is in view;
//                                   dropped when the page is left.
//   ["term", "before-off", ...]    what one OPENED row of that page reads: the
//                                   live tail and the helpers (again every 15 s),
//                                   the capture's conversation and the changed
//                                   files (once). Dropped when the row closes.
//   ["term", "restart"]            what the last restart of the machine closed,
//                                   how each stood and how far it came
//                                   (`GET /api/terms/restart`,
//                                   `terminal/restart/useRestart.ts`). The list
//                                   of terminals names its number
//                                   (`restart_rev`), so whatever re-lists
//                                   `["terms"]` refreshes it; every press answers
//                                   it. Read every 2 s only while terminals are
//                                   being opened or told to go on.
//   ["term", "restart", "row", id] one of them in full, only while its row is
//                                   open: git and the helpers are asked then.
//                                   60 s, kept in memory only.
//   ["term", "turns"]              the queue of heavy jobs on the host
//                                   (`GET /api/terms/turns`,
//                                   `terminal/turns/Turns.tsx`). The jobs keep it
//                                   themselves, so no event says that it changed:
//                                   finite staleTime and a poll of 30 s like the
//                                   memory figures, ONLY while the Terminals page
//                                   is mounted (TanStack stops it while the page
//                                   is hidden), every 2 s while a job is being
//                                   ended, none at all on a host without the queue.
//                                   Go first and Stop put their answer in.
//   ["term", "copy-plan", cwd, name]  what a separate copy of a project would be
//                                   (`GET /api/term-copies`,
//                                   `terminal/owncopy/useOwnCopy.ts`). Read
//                                   when the form of New session has a folder,
//                                   and for each name typed there. No event
//                                   ties to it.
//   ["term", "clone-look", address, parent, name]  what a clone of a repository
//                                   would be (`POST /api/term-clones/look`,
//                                   `terminal/fromrepo/useFromRepo.ts`): read for
//                                   each address typed in New session, and dropped
//                                   with the form. `["term", "clone-mine"]` is the
//                                   list of the person's own beside it, read once
//                                   in five minutes while the form is there.
//   ["term", "clones"]             the repositories that are fetched for new
//                                   projects (`GET /api/term-clones`,
//                                   `terminal/fromrepo/useClones.ts`). Read only
//                                   while the list of terminals says that there is
//                                   one, or this page began one; every 1.5 s while
//                                   one is under way, then no more.
//   ["term", "copies", id]         the copies (git worktrees) of a terminal's
//                                   repository (`GET /api/terms/{id}/copies`,
//                                   `terminal/changesview/copies.ts`). No event
//                                   says that one was made: read when the Changes
//                                   tab opens, on its Read again button, and when
//                                   Review changes has nothing to show.
//   ["term", "copyroots", id, filesAt]  which folders are copies of its
//                                   repository, and what is not committed in
//                                   those the session touched: for the links of
//                                   its conversation to kb-code
//                                   (`terminal/convview/useCopyRoots.ts`). Once
//                                   for each file list of the session.
//   ["term", "changes", id, base, copy?]  the changed files of a terminal's folder,
//                                   or of a copy of its repository
//                                   (`GET /api/terms/{id}/changes`,
//                                   `terminal/changesview/useChanges.ts`). No
//                                   event says that a file was written, and a
//                                   list that moves while it is read is worse
//                                   than an old one: read when Review changes
//                                   opens and on its Refresh button. While it
//                                   is open and the agent works, the folder is
//                                   read again at most every 30 s, only to say
//                                   that it changed; that answer is compared
//                                   and never put into the cache.
//   ["term", "browser", id]        who has the browser of a terminal's agent, one
//                                   word (`GET /api/terms/{id}/browser`,
//                                   `terminal/browser/useTermBrowser.ts`): never
//                                   the address of the page. No event says that a
//                                   page was opened: finite staleTime and a poll
//                                   of 10 s, ONLY while a door to the browser is
//                                   on screen, and one read when its view closes.
//                                   The view itself is a socket of its own and
//                                   puts nothing here.
//   ["terms", "way", id]            how the last change of a terminal's
//                                   conversation stands (`GET /api/terms/{id}/
//                                   way`, `terminal/ways/useWayStep.ts`): asked
//                                   only where kb changed one. A child of
//                                   `["terms"]`, so `term.state` and
//                                   `session.link` read it again in every
//                                   browser; polled (1.5 s) only while such a
//                                   change is under way.
//   ["terms", "move", sid]          whether a session that runs outside kb can be
//                                   moved here (`GET /api/terms/move/{sid}`,
//                                   `components/MoveHere.tsx`): finite staleTime
//                                   and a poll of 10 s, ONLY on the page of such a
//                                   session and only where it is on; every second
//                                   while a move runs.
//   ["terms", "way-plan", sid, turn]  what "From here" would do at one message
//                                   (`GET /api/terms/way`), while its sheet is
//                                   open; the same events read it again.
//   ["term", "diff", id, path, ...]  one file's lines. For Review changes the key
//                                   carries the base, the file's stamp and its
//                                   copy, so
//                                   a file that was written again is another
//                                   key.
//   ["term", "to-see", id, sid, finished]  what a finished turn left to look at, for
//                                   one card of the To review page
//                                   (`GET /api/terms/{id}/ls?recent=1` and
//                                   `GET /api/sessions/{sid}/memories`,
//                                   `terminal/review/ToSee.tsx`). `finished` is
//                                   the end of the turn, so the next end is
//                                   another key: one read each, when the card
//                                   comes near the screen. Finite staleTime
//                                   (5 min), no poll, no event.
//   ["term", "files", "kept"]      the files kept in kb, of every session
//                                   (`GET /api/terms/files/kept`,
//                                   `terminal/files/FromKb.tsx`), read from
//                                   the indexed pages about them: a file is on
//                                   the list only once its page is indexed.
//                                   Bridged on `artifact.indexed` and
//                                   `artifact.removed` of the files kb, behind a
//                                   burst gate; finite staleTime besides.
//                                   [.., "term", id] are those of one terminal
//                                   that has ended (`terminal/files/YouSent.tsx`),
//                                   refreshed with it.
//   ["term", "files", id, "recent"]  what was written in a terminal's folder
//                                   (`terminal/files/useAgentRecent.ts`), and
//   ["term", "files", id, "up", ""]  what he sent into it. Finite staleTime.
//                                   `session.captured` (the end of a turn)
//                                   refreshes both, only while a conversation
//                                   read of that session is on the page too.
//   ["sessions", "knowledge", "memories", sid]  the documents and memories a
//                                   session wrote (`GET /api/sessions/{sid}/
//                                   memories`): the Knowledge tab and "For you"
//                                   on the Files tab. A draft is
//                                   there with its artifact, not with a capture,
//                                   so `artifact.indexed` (not of a transcript)
//                                   and `artifact.removed` refresh it behind a
//                                   burst gate. The other `knowledge` lanes are
//                                   only marked stale, by a capture
//                                   (`CAPTURE_AT_REST`).
//   ["sessions", "knowledge", "similar", sid]  sessions that began as this one
//                                   (`hooks/useSimilarSessions.ts`), asked when
//                                   the section on the session page is opened.
//   ["memories", "find" | "one" | "aside", ...]  the Knowledge tab: its search,
//                                   one opened memory, what is set aside
//                                   (`terminal/rail/knowledge/useKnowledge.ts`).
//                                   The memory events refresh them.
//   ["term", "limits"]             how much of each plan signed in on the host
//                                   is used (`GET /api/usage-limits`,
//                                   `terminal/limits/useUsageLimits.ts`). No
//                                   event says that it changed: finite
//                                   staleTime (5 min, the runner asks omp no
//                                   more often), a 5 min interval ONLY while
//                                   the hub's strip or a terminal header whose
//                                   plan is known is mounted (TanStack stops
//                                   it while the page is hidden),
//                                   refetchOnWindowFocus and a Refresh button.
//   ["term", "starts"]             the projects the launcher offers
//                                   (`GET /api/term-starts`,
//                                   `terminal/starts/useTermStarts.ts`). A
//                                   session starts or ends without an event that
//                                   would change this list alone: finite
//                                   staleTime (1 min), no poll, read by the
//                                   pages with a New session button and again
//                                   when the launcher opens on an older one.
//   ["term", "who-used", span, provider]  whose tokens the last hours were
//                                   (`GET /api/usage-by-session`,
//                                   `terminal/limits/useUsageBySession.ts`). Read
//                                   only while "Who used it" is open: finite
//                                   staleTime (1 min), no poll, a Refresh button.
//                                   `["term","who-used","day",since,until]` is
//                                   the same of one day, for the Worklog
//                                   (`hooks/useDay.ts`), read with it.
//   ["sessions", "card", sid]      A4 — one session's `kb-session-card/1`
//                                   (`GET /api/sessions/{sid}/card`,
//                                   `hooks/useSessionCard.ts`). Finite
//                                   lifetime, bridge-owned, no poll
//                                   (staleTime Infinity, no refetchInterval —
//                                   not a new #23 exception). Each kind reaches
//                                   only the cards it can change: session.state
//                                   the session's own card, those of sessions
//                                   running in its terminal, and any read over
//                                   a minute ago (`sessionReadAged`: some lanes
//                                   have no event of their own),
//                                   session.captured the captured session's
//                                   card and those of the parent, root and
//                                   continued session the event names,
//                                   slate.updated the cards on that slate,
//                                   dispatch.updated the sessions it names,
//                                   session.link all that are mounted.
//   ["sessions", "conversation", sid] CONVRAIL — the terminal Conversation
//                                   rail's `GET /api/sessions/{sid}/view
//                                   ?fields=conversation` projection
//                                   (`hooks/useConversation.ts`). staleTime
//                                   Infinity, no polling; the queryFn sends
//                                   the held capture_gen back as conv_gen and
//                                   keeps its rows on `unchanged:true`.
//                                   Invalidated on session.captured
//                                   (scoped to the captured session, any part
//                                   of its chain): the projection is built from
//                                   the capture, so a live-state change cannot
//                                   move it. session.link reads it again too:
//                                   where other sessions part is not in the
//                                   capture, so it can change with the same
//                                   capture_gen (`useConvTurns`).
//   ["sessions", "card", sid, "children"] A4 — the card's paged children
//                                   (`GET /api/sessions/{sid}/children`,
//                                   the session page's own useInfiniteQuery).
//                                   Same lifetime/ownership as the card above;
//                                   distinct key (different response).
//   ["session", sid]               FXA4 — one session's detail bundle
//                                   (`hooks/useSessions.ts` `useSessionDetail`):
//                                   the session page's ChecksSection/title/
//                                   transcript-reader source: ten requests.
//                                   Bridged on session.state,
//                                   session.captured and session.memory_recalls
//                                   for that session (and on any session.state
//                                   once read over a minute ago); no lane of it
//                                   shows a slate. Finite lifetime,
//                                   bridge-owned, no poll.
//   ["session", sid, "head"]       the session's own row alone, one request
//                                   (`hooks/useSessionHead.ts`); rides the
//                                   key above.
//   ["readingProgress", kb]        per-kb progress map; ["…", kb, "doc", id] is
//                                  the open document's read state and mark
//                                  (`hooks/useReadMark.ts`)
//   ["recordsReading", kb]         does the corpus record reading? No request:
//                                  written from every visit's open response
//   ["calendar", kb]               W2.10 — per-UTC-day event density for the
//                                  gallery's activity calendar
//                                  (`fetchCalendar`, `GET .../history/
//                                  calendar`). Bridged directly (not
//                                  burst-gated) on `history.recorded` below,
//                                  same non-gated shape as the
//                                  readingProgress/resurface/lists
//                                  invalidations it sits beside — a fresh
//                                  visit/search/comment shifts today's
//                                  bucket. `history.recorded` comes once per
//                                  row, page turn or mark, never per scroll,
//                                  so it's already not a bursty event stream.
//   ["timeline", kb, from, to]     W3.C-b — the reflection canvas's four
//                                  day-bucketed lanes (`GET /api/kb/{kb}/
//                                  timeline?from=&to=`, `fetchTimeline`,
//                                  `components/ReflectionCanvas.tsx`).
//                                  staleTime Infinity, window PINNED at
//                                  mount (an unpinned trailing `to` would
//                                  change the key every render tick — the
//                                  same rule ["calendar", kb] follows). The
//                                  from/to slots are part of the key because
//                                  the wire resolves each lane's artifact-id
//                                  set for the REQUESTED WINDOW: the brush
//                                  is pure client state over already-fetched
//                                  buckets (dragging refetches NOTHING), and
//                                  only *activating* the brush→gallery pivot
//                                  fetches the brushed sub-window — a cache
//                                  HIT when the brush is the whole window,
//                                  since both bounds snap to whole UTC days.
//                                  Bridged by PREFIX (["timeline", kb]) on
//                                  the three handlers below that can move a
//                                  lane: history.recorded (read + comment),
//                                  artifact churn (created), session.captured
//                                  (session). NO SSE subscription of its own
//                                  (#23/#24)
//   ["daycard", kb]                 Unit 2 — the desk radiator (`/ambient`,
//                                  `GET /api/kb/{kb}/daycard?format=json`,
//                                  `fetchDaycard`). A 4th documented
//                                  exception to the SSE-bridge rule (see
//                                  "Deliberately NOT bridged" below): this
//                                  route wants a slow wall-clock refresh
//                                  (`refetchInterval`), not SSE-precise
//                                  invalidation — it's an explicitly ambient
//                                  display, not a live collaboration feed.
//   ["desk"] / ["desk", kb]        kb desk v2 — GET /api/desk (fleet-wide,
//                                  or ?kb= for one corpus). Joins the
//                                  documented no-SSE-tie set (daycard /
//                                  live tail / presence / doclens): finite
//                                  staleTime (60s) + refetchOnWindowFocus,
//                                  NO SSE wiring. See "Deliberately NOT
//                                  bridged" below and hooks/useDesk.ts.

//   ["staleAnchors"]               stale-anchor dashboard rows
//   ["exclusions", kb]             per-file exclusion rows (v0.24 X4)
//   ["search", ...args]            full search-page results (Track F). Churn in
//                                  another corpus leaves a one-corpus search
//                                  alone, and a transcript landing leaves a
//                                  fleet-wide search alone (transcripts are not
//                                  search results unless asked for)
//   ["search-wide", "reference" | "documents" | "conversations" | "memories" | "boards", words, options]
//                                  the wide half of the page Search
//                                  (`hooks/useWideSearch.ts`), asked after a
//                                  pause or on Enter. Outside the ["search"]
//                                  prefix on purpose: it is the dear question,
//                                  and its rows must not move because something
//                                  was written somewhere. Finite staleTime
//                                  (5 min; a pasted reference 0) and a Try again
//   ["search-wide", "projects"]    what the choice Project offers; 5 min
//   ["search-recent", kb, user]    the person's last searches, for the empty
//                                  page (`components/search/SearchStart.tsx`);
//                                  staleTime 0, read when it is shown
//   ["zeroHitQueries", kb, limit]  W1.search — per-kb zero-hit query ring
//                                  (volatile, resets per daemon boot —
//                                  staleTime 0, not bridged; same shape
//                                  as the pre-existing ["queries", kb, n])
//   ["zeroHitQueries", "all", limit] W1.pulse — cross-kb fan-out twin
//                                  (`GET /api/queries/zero-hit`), backing
//                                  the census panel's fleet-wide list.
//                                  Same volatile/staleTime-0/not-bridged
//                                  shape as the per-kb variant above — the
//                                  literal "all" in the kb slot keeps it a
//                                  distinct cache entry.
//   ["stats", kb]                  W1.pulse — per-kb doc-count/error stats
//                                  (`GET /api/kb/{kb}/stats`) for the
//                                  vital-signs strip. Plain useQuery,
//                                  staleTime 0 (background data — cheap to
//                                  refetch on mount, not worth a bridge
//                                  wire for a quiet count that's wrong for
//                                  at most one visit)
//   ["atlasLabels", kb]            c-TF-IDF cluster labels (W1.atlas) —
//                                  bridged on atlas.recompute.complete /
//                                  atlas.recluster.complete below
//   ["atlasPoints", kb]            W3.M-c — the FULL-corpus atlas point set
//                                  (`GET /api/kb/{kb}/atlas/points`,
//                                  `useAtlasPoints`), the fix for the atlas
//                                  view silently drawing only the gallery's
//                                  first paged `useDocs` fetch. Bridged on
//                                  the same atlas.recompute.complete /
//                                  atlas.recluster.complete pair as
//                                  ["atlasLabels", kb] above — both change
//                                  together (coords/cluster rewrite).
//   ["atlasHistory", kb]           W3.T-c — the atlas time-lapse's FRAME LIST
//                                  (`GET /api/kb/{kb}/atlas/history`,
//                                  `useAtlasHistory`), newest first, metadata
//                                  only. Bridged on `atlas.snapshot.recorded`
//                                  below (the one event that appends a frame).
//                                  Lazy: AtlasView passes `undefined` until
//                                  the operator opens the scrubber, so a plain
//                                  atlas visit never fetches it.
//   ["atlasFrame", kb, id]         W3.T-c — ONE frame's points, already
//                                  Procrustes-aligned SERVER-SIDE against the
//                                  newest frame (`GET .../atlas/history/{id}`,
//                                  `useAtlasFrame`). Fetched only once a frame
//                                  is actually scrubbed to; a stored frame's
//                                  own points never change, so the entry is
//                                  immutable in practice and a played-through
//                                  time-lapse replays out of cache. Bridged on
//                                  the same `atlas.snapshot.recorded` as the
//                                  list above — NOT for its own sake but
//                                  because a new frame changes the DEFAULT
//                                  align_to (the newest frame), which is baked
//                                  into every cached frame's coordinates.
//   ["atlasField", kb]             W3.F-c — the OPERATOR FIELD: the raw JSON
//                                  Canvas sidecar a hand placed (`GET
//                                  /api/kb/{kb}/atlas/field`,
//                                  `hooks/useAtlasField.ts`). Bridged on
//                                  `atlas.field.updated` below (the daemon
//                                  emits it on every PUT — including this
//                                  SPA's own debounced drag-end write, so a
//                                  second tab/CLI edit converges without a
//                                  poll). Lazy: AtlasView passes `undefined`
//                                  until the onion-skin overlay is switched
//                                  on, so a plain atlas visit costs nothing.
//   ["atlasField", kb, "disagreement"] W3.F-c — the same field JOINED against
//                                  the machine layout: per-doc displacement,
//                                  Procrustes-aligned SERVER-SIDE (`GET
//                                  .../atlas/field/disagreement`). Nested
//                                  under the sidecar's key ON PURPOSE — every
//                                  invalidation that moves EITHER half of the
//                                  comparison is a prefix match on
//                                  ["atlasField", kb]: `atlas.field.updated`
//                                  (the operator half) and the
//                                  atlas.recompute/recluster pair below (the
//                                  machine half — new coords mean a new fit).
//                                  The SPA must never re-run that alignment
//                                  itself; the daemon owns it so `kb atlas
//                                  field diff` and the map agree exactly.
//   ["atlasSimilar", kb, id]       true (embedding-space) neighbors for one
//                                  atlas dot (W2.3b true-neighbors rail,
//                                  `GET /api/kb/{kb}/atlas/similar/{id}`).
//                                  Plain useQuery, NOT bridged: there is no
//                                  per-artifact "embedding changed" event,
//                                  and the same atlas.recompute.complete
//                                  that would invalidate it already forces
//                                  AtlasView's docs refetch (which remounts
//                                  the inspector's selection) — a page
//                                  revisit or new selection naturally
//                                  refetches this key.
//   ["echoes", kb]                 on-this-day + session-echoes strip
//                                  (W2.2, `GET /api/kb/{kb}/echoes`) — plain
//                                  useQuery, NO bridge wiring: nothing SSE
//                                  marks an anniversary stale intra-day (the
//                                  date join is a pure function of the
//                                  clock), so a page revisit or the next
//                                  natural remount recomputes it for free —
//                                  same non-bridged shape as the
//                                  funnel/research-rollup entries above
//   ["changes", since]             OL IDEA5 — `GET /api/changes?since=`, the
//                                  Front Page "since you left" strip (the
//                                  PROJECT axis: sessions + commits + slate
//                                  posts). staleTime Infinity; bridged by
//                                  ONE burst gate fired on session.captured,
//                                  slate.updated and slate.deleted below. No
//                                  new SSE kind: a capture or a slate append
//                                  is the only thing that can change it.
//   ["changes", "day", since, until, project]  the Worklog
//                                  (`hooks/useDay.ts`), some days of the same
//                                  route; null for all projects. The gate above
//                                  reaches it by prefix. What is open or waits
//                                  now has no event there, so it is also
//                                  finite-stale (1 min) and, on days that are
//                                  not over, read again on window focus.
//   ["slates"]                     SL4 — GET /api/slates: every slate's slug,
//                                  head seq, topics and per-section counts.
//                                  ONE entry shared by the /slates list and
//                                  the nav attention chip (the Z4 ["inbox"]
//                                  shape). staleTime Infinity; bridged on
//                                  slate.updated / slate.deleted below.
//   ["slate", slug]                SL4 — GET …/{slug}?view=board, the board
//                                  projection. ["slate", slug, "topic", t] is
//                                  the ?topic= filtered variant (its own
//                                  segment, so a topic named "history" cannot
//                                  collide with the key below) and rides the
//                                  same prefix.
//   ["slate", slug, "history"]     SL4 — GET …/{slug}/history, the drawer's
//                                  dropped/superseded rows. `enabled` only
//                                  while the drawer is open; a strict
//                                  extension of the key above, so one
//                                  ["slate", slug] invalidation reaches it.
//   ["slateGrounding", kb, path, line]
//                                  SL7d/D29 — kb-code's codelens answer for
//                                  ONE `path:` ref on a found/tried card
//                                  (`useSlateGrounding`). DELIBERATELY NOT a
//                                  ["slate", …] extension: it is a
//                                  cross-daemon read that a slate append
//                                  cannot change, so a slate.updated
//                                  invalidation must not refetch it. Joins
//                                  the doclens no-SSE-tie set below (30s
//                                  staleTime, retry: false, nothing
//                                  persisted); fetched only when the active
//                                  kb has a code_url.
//   ["prompt", kb, id]             W2.11 — one artifact's stored generation
//                                  prompt (`GET /api/kb/{kb}/artifacts/{id}/
//                                  prompt`), staleTime Infinity. Plain
//                                  useQuery, NOT bridged: prompts only
//                                  change on reindex (the source HTML's
//                                  `<template id="kb-prompt">` was edited),
//                                  and the existing broad `artifact.indexed`
//                                  invalidation (below) already covers that
//                                  — no dedicated event, same reasoning as
//                                  `["atlasSimilar", kb, id]` above.
//   ["ebook", kb, target]          what the book of a document or a folder
//   ["ebook", kb, "list", listId]  (of a reading list) would hold, and what kb
//                                  remembers of its last sending (`GET
//                                  …/ebook/plan`, `components/EbookModal.tsx`).
//                                  No event says that an `ebook.toml` changed,
//                                  so staleTime 0 and gcTime 0: every opening
//                                  of the dialog reads it anew. `ebook.sent` /
//                                  `ebook.failed` reach one that is open.
//   ["ebooks"]                     the books that were sent to Folio (`GET
//                                  /api/ebooks`, `hooks/useEbooks.ts`): the
//                                  Settings page and its Ebooks tab. Bridged
//                                  on `ebook.sent` / `ebook.failed`, one per
//                                  sending, so no burst gate; the tab also
//                                  reads it when it opens, because the count
//                                  of notes that came back has no event.
//   ["sessionCard", "code", sid, repo]  A5 — kb-code's
//                                  `kbc-session-card/1` for one session
//                                  (`hooks/useCodeLane.ts`). Joins the
//                                  doclens no-SSE-tie set (finite staleTime,
//                                  retry: false, nothing persisted); fetched
//                                  only when the session's corpus has a
//                                  code_url.

/// The longest wait between two refetches of a deeply scrolled Library.
const DOCS_COOLDOWN_MAX_MS = 10_000;

/// An infinite query refetches all its loaded pages, one after another, and an
/// event cannot say which of them its document moved. Waiting one cooldown per
/// loaded page keeps the request rate the same at any scroll depth.
function docsCooldownMs(kb: string): number {
  let pages = 1;
  const mounted = queryClient
    .getQueryCache()
    .findAll({ queryKey: kb ? ["docs", kb] : ["docs"], type: "active" });
  for (const q of mounted) {
    const held = (q.state.data as { pages?: unknown } | undefined)?.pages;
    if (Array.isArray(held)) pages = Math.max(pages, held.length);
  }
  return Math.min(pages * BURST_COOLDOWN_MS, DOCS_COOLDOWN_MAX_MS);
}

/// `["sessions", family, …]` reads of a finished capture that a re-capture makes
/// stale but that must not refetch under whoever is reading them (a whole
/// transcript).
const CAPTURE_AT_REST: ReadonlySet<unknown> = new Set([
  "replay",
  "outline",
  "images",
  "knowledge",
]);

/// Aggregates over every capture: any capture or deletion can move them.
const CAPTURE_AGGREGATES: ReadonlyArray<readonly string[]> = [
  ["session-folders"],
  ["artifact-sessions"],
  ["why"],
];

/// Start the SSE → invalidation bridge. Idempotent by convention (call
/// once from main.tsx); returns a teardown for symmetry/HMR.
export function startSseInvalidationBridge(): () => void {
  const offs: Array<() => void> = [];
  const on = (
    type: string,
    fn: (payload: Record<string, unknown>) => void,
  ) => {
    offs.push(sse.subscribeEvent(type, fn));
  };
  const kbOf = (p: Record<string, unknown>): string | undefined =>
    typeof p.kb === "string" ? p.kb : undefined;
  const sidOf = (p: Record<string, unknown>): string | null =>
    typeof p.session_id === "string" && p.session_id ? p.session_id : null;
  const patchTerms = (sid: string, p: Record<string, unknown>): void =>
    patchQuery<TermRow[]>(queryClient, ["terms"], (rows) => {
      if (!Array.isArray(rows)) return rows;
      const next = rows.map((r) => {
        if (r.session_id !== sid) return r;
        const blocked = typeof p.blocked === "boolean" ? p.blocked : r.blocked;
        const state = typeof p.state === "string" ? (p.state as TermRow["state"]) : r.state;
        return blocked === r.blocked && state === r.state ? r : { ...r, blocked, state };
      });
      return next.some((r, i) => r !== rows[i]) ? next : rows;
    });
  const invalidate = (
    queryKey: readonly unknown[],
    predicate?: (q: Query) => boolean,
  ) => {
    invalidateFromEvent(queryClient, predicate ? { queryKey, predicate } : { queryKey });
  };
  /// Stale for the next mount, no request now.
  const markStale = (
    queryKey: readonly unknown[],
    predicate?: (q: Query) => boolean,
  ) => {
    invalidateFromEvent(queryClient, { queryKey, predicate, refetchType: "none" });
  };
  /// `[...prefix, sid, …]` entries of one session, any part of its chain; the
  /// whole prefix when the event named no session.
  const invalidateSession = (prefix: readonly unknown[], sid: string | null) => {
    if (sid === null) invalidate(prefix);
    else invalidate(prefix, (q) => sameSession(q.queryKey[prefix.length], sid));
  };

  // Artifact churn — bursty (initial walk, reindex): throttled per kb. What
  // changed is gathered over the window, so the trailing call covers all of it.
  const churnByKb = new Map<string, DocChurn>();
  const churnGate = makeBurstGate((kb) => {
    const churn = churnByKb.get(kb) ?? emptyChurn();
    churnByKb.delete(kb);
    invalidate(kb ? ["doc", kb] : ["doc"]);
    // FS3 — the tag facet list (gallery + search rail) shifts as artifacts
    // are (re)indexed; refresh it on the same burst-gated churn.
    invalidate(kb ? ["tags", kb] : ["tags"]);
    // v0.22 — the gallery left-rail category facet + the reader's
    // category count read /facets; the rail's versions-count badge
    // reads the version timeline. Both shift on (re)index — refresh on the
    // same gate (there is no version.* event; artifact.indexed is the signal).
    invalidate(kb ? ["facets", kb] : ["facets"]);
    invalidate(kb ? ["folders", kb] : ["folders"]);
    // A version timeline belongs to one file. The others are only marked: a
    // git commit has no event of its own, so a timeline opened later re-reads.
    markStale(kb ? ["versions", kb] : ["versions"]);
    invalidate(kb ? ["versions", kb] : ["versions"], (q) =>
      churnNamesArtifact(churn, q.queryKey[2]),
    );
    // The reader rail's Links badge/neighbor lists read the corpus-wide
    // edge list (["edges", kb]); links shift as artifacts are (re)indexed
    // and there is no dedicated edge.* event, nor does the event say whether
    // the document's links moved — refresh on the same churn.
    invalidate(kb ? ["edges", kb] : ["edges"]);
    // DCB W1.D — code refs shift as artifacts are (re)indexed; no
    // dedicated code_refs.* event (record_code_refs never bumps the
    // generation, amendment 2 — the churn signal is artifact.indexed
    // itself, same reasoning as ["edges", kb] above). ["codeRefs", kb, docId]
    // is extracted from that one document; ["codeRefs", kb, "::feed"] lists the
    // corpus.
    invalidate(
      kb ? ["codeRefs", kb] : ["codeRefs"],
      (q) => q.queryKey[2] === "::feed" || churnNamesArtifact(churn, q.queryKey[2]),
    );
    // Track F — the search pages (every q/mode/scope/filter variant) that could
    // return a changed document; only the mounted query refetches.
    invalidate(["search"], (q) => churnReachesSearch(churn, kb, q.queryKey));
    // W3.C-b — the reflection canvas's `created` lane buckets on mtime, so
    // artifact churn moves it (prefix match hits every from/to window).
    invalidate(kb ? ["timeline", kb] : ["timeline"]);
    invalidate(
      kb ? ["docs", kb] : ["docs"],
      (q) => q.queryKey[2] === "siblings" && churnReachesFolder(churn, q.queryKey[3]),
    );
  });
  const docsGate = makeBurstGate(
    (kb) => invalidate(kb ? ["docs", kb] : ["docs"], (q) => q.queryKey[2] !== "siblings"),
    docsCooldownMs,
  );
  const docsChurned = (p: Record<string, unknown>, transcript: boolean) => {
    const kb = kbOf(p) ?? "";
    const churn = churnByKb.get(kb) ?? emptyChurn();
    addChurn(churn, p, transcript);
    churnByKb.set(kb, churn);
    churnGate(kb);
    docsGate(kb);
  };
  // A capture is an indexed artifact too: session.captured names it just before
  // its artifact.indexed, which is how that event is known to be a transcript
  // (its own payload carries no category).
  const landingTranscripts = new Set<string>();
  const artifactKey = (p: Record<string, unknown>) =>
    `${String(p.kb ?? "")}/${String(p.artifact_id ?? "")}`;
  on("artifact.indexed", (p) => {
    const transcript = landingTranscripts.delete(artifactKey(p));
    docsChurned(p, transcript);
    // Transcripts are never recalled, so one landing leaves the memories alone.
    if (!transcript) {
      memoriesGate("memories");
      shownGate("");
    }
    keptChurned(p);
  });
  // v0.24 X4 — artifact.excluded/included join the churn gate: the exclusion
  // cascade's artifact.removed / re-include's artifact.indexed ride the ingest
  // pipeline asynchronously, so the intent-level kinds ALSO kick the gallery
  // (belt-and-braces; the burst gate collapses the pair to one refetch).
  for (const t of ["artifact.removed", "artifact.excluded", "artifact.included"]) {
    on(t, (p) => docsChurned(p, false));
  }
  // The Settings → Excluded pane's row set — targeted, low-rate events, so a
  // direct (un-gated) invalidation keeps the pane snappy after each action.
  for (const t of ["artifact.excluded", "artifact.included"]) {
    on(t, (p) => {
      const kb = kbOf(p);
      invalidate(kb ? ["exclusions", kb] : ["exclusions"]);
    });
  }

  // Z4 — the fleet-wide inbox (Header badge + /inbox route) shares one
  // ["inbox"] query across every corpus, refreshed by a federated fan-out.
  // Comment mutations arrive one-per-HTTP-call (a triage session = up to 2N
  // events for N comments), so collapse a storm to one leading + one trailing
  // fan-out per window through the same burst gate the docs churn uses.
  const inboxGate = makeBurstGate(() => invalidate(["inbox"]));
  // Low-rate, targeted events: direct invalidation.
  const commentsUpdated = (p: Record<string, unknown>) => {
    const kb = kbOf(p);
    const id = typeof p.artifact_id === "string" ? p.artifact_id : undefined;
    // The open document's own review data stays immediate (the reader is
    // watching it); only the fleet inbox aggregation is burst-gated.
    invalidate(kb && id ? ["review", kb, id] : ["review"]);
    inboxGate("inbox");
    // Resurface strip — open-comment counts are half its score.
    invalidate(kb ? ["resurface", kb] : ["resurface"]);
    // v0.40 TN — the operator's private-note browser rides the SAME event
    // (a tag / private-flag edit IS a comment mutation), so it needs no
    // subscription of its own — see the key contract above. Direct, not
    // burst-gated: tagging a comment is a one-click-per-human-action rate.
    invalidate(["review-notes"]);
  };
  on("comments.updated", commentsUpdated);
  // v0.44 P2 — a note-only write emits no daemon event, so the SPA's own
  // review mutations announce themselves (this tab directly, the operator's
  // other tabs over a BroadcastChannel) and land in the SAME handler.
  offs.push(onReviewMutation((t) => commentsUpdated({ kb: t.kb, artifact_id: t.artifact_id })));
  for (const t of ["note.created", "note.updated", "note.deleted"]) {
    on(t, () => invalidate(["notes"]));
  }
  for (const t of ["anchor.added", "anchor.removed"]) {
    on(t, () => invalidate(["anchors"]));
  }
  // RL-track — every list.* / list.entry.* kind refreshes the index and
  // the targeted detail. Header events carry `id`; entry events carry
  // `list_id` (the payload contract the routes + ListAnchorHook pin).
  const listTargets = (p: Record<string, unknown>) => {
    invalidate(["lists"]);
    const kb = kbOf(p);
    const id =
      typeof p.list_id === "string"
        ? p.list_id
        : typeof p.id === "string"
          ? p.id
          : undefined;
    invalidate(kb && id ? ["list", kb, id] : ["list"]);
  };
  for (const t of [
    "list.created",
    "list.updated",
    "list.deleted",
    "list.entry.added",
    "list.entry.updated",
    "list.entry.removed",
    "list.entry.anchor_stale",
    "list.entry.anchor_resolved",
  ]) {
    on(t, listTargets);
  }
  // W2.4 — board.updated {kb, list_id}: one whole-doc PUT already
  // debounced client-side (BoardCanvas.tsx), so a direct (un-gated)
  // invalidation is enough — mirrors comments.updated's per-artifact
  // targeting above.
  on("board.updated", (p) => {
    const kb = kbOf(p);
    const listId = typeof p.list_id === "string" ? p.list_id : undefined;
    invalidate(kb && listId ? ["board", kb, listId] : ["board"]);
  });
  // W2.15b — proposal.created (submit) / proposal.resolved (approve or
  // reject): one write per human/agent action, so a direct invalidation is
  // enough (no burst risk — mirrors board.updated above).
  for (const t of ["proposal.created", "proposal.resolved"]) {
    on(t, () => invalidate(["proposals"]));
  }
  for (const t of ["ebook.sent", "ebook.failed"]) {
    on(t, () => {
      invalidate(["ebooks"]);
      invalidate(["ebook"]);
    });
  }
  // BPH-B2 -- spa.error is already thinned server-side (new fingerprint or a
  // count step), so no burst gate. The Settings line's query is the only holder.
  on("spa.error", () => invalidate(["client-errors"]));
  // LSC-4 — session.state fires only on an actual derived-state TRANSITION
  // (never per beat, per LSC-2's server-side doc comment), so a direct
  // (un-gated) invalidation is enough — the same low-rate shape as
  // board.updated/proposal.* just above. Sharpens the lists of what runs and the Header
  // chip the moment a session flips working<->waiting<->finished, rather
  // than waiting out useLiveSessions' own ~10s poll.
  //
  // Every running session fires this at least twice a turn, so only the
  // live list (one request, shared by the whole tab) answers for all of them;
  // the per-session reads refetch for the session that moved. The capture-built
  // reads (conversation, files, commits) are not here: a state change cannot
  // move them, and session.captured refreshes them.
  on("session.state", (p) => {
    const sid = sidOf(p);
    invalidate(["sessions", "live"]);
    // The terminals list copies the question and the state at its own pace: it
    // gets them from the event, without a request of its own.
    if (sid !== null) patchTerms(sid, p);
    // A4 — a live-state flip changes the card's `live` + `terminal` lanes.
    if (sid === null) invalidate(["sessions", "card"]);
    else invalidate(["sessions", "card"], (q) => cardFollowsState(q, sid) || sessionReadAged(q));
    // FXA4 — the session page's ChecksSection/title/transcript reader ride
    // `useSessionDetail` under the singular ["session", sid] prefix (NOT
    // under ["sessions"]). Its readings, comments and memories lanes move
    // between captures with no event of their own, so it follows the card.
    if (sid === null) invalidate(["session"]);
    else invalidate(["session"], (q) => sameSession(q.queryKey[1], sid) || sessionReadAged(q));
  });
  // DISP14 — dispatch.updated fires once per ledger append (ids and derived
  // state only). The whole ["dispatch"] prefix re-reads (list, pending, policy,
  // the sessions-page probe), and the session card's `control` lane counts the
  // same rows for the sessions an act is from or to. The event names all of
  // them; a row that names none (an operator policy) can move any card. No
  // burst gate: appends are operator- or agent-paced.
  on("dispatch.updated", (p) => {
    invalidate(["dispatch"]);
    const named = [p.from_session, p.to_session, p.act_from_session, p.act_to_session].filter(
      (s) => typeof s === "string" && s !== "",
    );
    if (named.length === 0) invalidate(["sessions", "card"]);
    else {
      invalidate(["sessions", "card"], (q) => named.some((s) => sameSession(q.queryKey[2], s)));
    }
  });
  // GSPA1 — guest.updated fires once per acts-ledger append (a pause, a resume, an
  // observed key change), never per guest call. It re-reads the Guests board's
  // overview, the whole ["guest"] prefix and nothing else: the activity feed
  // lives under ["guestlog"] on purpose (see "Deliberately NOT bridged").
  on("guest.updated", () => {
    invalidate(["guest"]);
  });
  // T14 — term lifecycle/state changes re-list the terminals. The kinds
  // are registered server-side in routes/schema.rs (TERM_*_KEYS); they
  // fire only on a lifecycle/state CHANGE, so no burst gate is needed.
  on("term.created", () => invalidate(["terms"]));
  on("term.ended", () => invalidate(["terms"]));
  on("term.state", () => invalidate(["terms"]));
  // BPH-S3 — pause to free memory. `term.pause` (planned/pausing/cancelled/paused/failed/would) changes a row (a warn
  // window opens, a row ends as paused) and the "Next to pause" queue; `term.memory` fires only on a CHANGE of
  // the pressure state (never per sample) and moves the strip alone. No new stream, no burst gate (#24).
  on("term.pause", () => {
    invalidate(["terms"]);
    invalidate(["term", "memory"]);
  });
  on("term.memory", () => invalidate(["term", "memory"]));
  // A person gave a session a name, or took it back (payload is the session's id only). A name is on many pages, and
  // this happens at a person's pace: every read that shows one, whichever session it is of.
  on("session.named", (p) => {
    for (const key of SESSION_NAME_READS) {
      if (key[0] === "session") invalidateSession(key, sidOf(p));
      else invalidate(key);
    }
  });
  // A named group was made, renamed, kept or closed, or something was moved: which one each terminal is in is in the
  // list of terminals (payload is the rev only).
  on("groups.changed", () => {
    invalidate(["groups"]);
    invalidate(["terms"]);
  });
  // The operator put a terminal somewhere else in its list, or one took the place of the one before it: the order is
  // in the list of terminals (payload is the rev only).
  on("term.order", () => invalidate(["terms"]));
  // A link between two sessions was made or taken back (payload is the rev only): the terminals say where they came
  // from, the page of a session names its ways, and a conversation has a line where another one parts. The rows of a
  // named group (`["group-sessions"]`) do not move while they are read.
  on("session.link", () => {
    invalidate(["terms"]);
    invalidate(["sessions", "card"]);
    invalidate(["sessions", "conversation"]);
  });
  // CMDSETTINGS — the command catalogue overlay changed (payload is the rev only).
  on("term.commands", () => invalidate(["term", "commands"]));
  // The operator's saved launches changed (payload is the rev only).
  on("term.launches", () => invalidate(["term", "launches"]));
  // The ideas of a project changed: an agent wrote one down, or one was started or closed (payload is the rev only).
  on("ideas.changed", () => invalidate(["ideas"]));
  // A session was looked at on some device (payload is the rev only). The page that said so has that list already.
  on("term.looked", (p) => {
    const known = queryClient.getQueryData<{ rev: number }>(["term", "looked"]);
    if (known === undefined || known.rev !== p.rev) invalidate(["term", "looked"]);
  });
  // The quiet hours changed on some device (payload is the rev only); they are read with the push devices.
  on("term.quiet", () => invalidate(["term", "push"]));
  // PQUI — a project's prompt queue changed (payload {project, rev}), or what a
  // message marked "send when done" waits for (the same rev). Any rev
  // change, a drop back to 0 included, is a reload: invalidation never compares
  // revisions. A payload without a string project invalidates every queue. The
  // marked messages of all projects are one more read of the same files.
  on("term.prompts", (p) => {
    invalidate(typeof p.project === "string" ? ["term", "prompts", p.project] : ["term", "prompts"]);
    invalidate(["term", "when-done"]);
  });
  // memory.* in full, plus artifact.removed (a forgotten memory is a removed
  // artifact). A session capture is not among them: a transcript is never
  // recalled, and what a capture does change under this prefix has its own
  // handlers below.
  //
  // Every ["memories","related",…] entry is backed by a server-side EMBEDDING
  // recall, and an ingest or a reindex arrives in bursts. Route the whole
  // ["memories"] invalidation through a burst gate (one fixed key) so a storm
  // collapses to one leading + one trailing refetch per window — same shape as
  // the docs churn — instead of re-running recall per event.
  //
  // artifact.indexed (from the docs handler above, which knows a transcript when
  // it sees one)/excluded/included ALSO ride this gate (dual-purpose,
  // same pattern as artifact.removed above): a salience PATCH or a
  // soft-forget deliberately emits no SSE of its own (see
  // crates/kb-server/src/routes/memory.rs's `patch_salience` doc comment) —
  // the only AUTHORITATIVE signal that state actually changed is the
  // watcher's debounced reindex completing and emitting artifact.indexed
  // (or, for an exclude/include toggle, the matching artifact.excluded/
  // included). Without this, the ["memories"] query is only ever
  // invalidated by earlier, racier triggers, and if that early refetch
  // lands before the reindex commits, nothing invalidates again — the
  // /memory view shows stale salience/un-forgotten rows forever.
  const memoriesGate = makeBurstGate(() => invalidate(["memories"]));
  for (const t of [
    "memory.ingested",
    "memory.stale",
    "memory.resolved",
    "memory.forgotten",
    "memory.linked",
    "memory.unlinked",
    "artifact.removed",
    "artifact.excluded",
    "artifact.included",
  ]) {
    on(t, () => memoriesGate("memories"));
  }
  // What a session wrote into kb. The event names no session, so every one of these reads is asked again, if it is
  // on the page.
  const shownGate = makeBurstGate(() => invalidate(["sessions", "knowledge", "memories"]));
  // `KEPT_KEY` of terminal/files/keptApi.ts, written out: that module brings terminal code into the entry chunk.
  const keptGate = makeBurstGate(() => invalidate(["term", "files", "kept"]));
  const keptChurned = (p: Record<string, unknown>) => {
    const files = knownIdentity()?.terminal?.files?.kb;
    if (files !== undefined && kbOf(p) === files) keptGate("");
  };
  on("artifact.removed", (p) => {
    shownGate("");
    keptChurned(p);
  });
  // The owner said something of a memory, or took it back (payload {kb, id}): at a person's pace, so no gate of its
  // own. The rows of a session's memories say it too, whichever session is on the page.
  on("memory.verdict", () => {
    memoriesGate("memories");
    invalidate(["sessions", "knowledge"]);
  });
  // A live turn got memories (payload {session_id, n}). Every turn of every session does, so it reads only what this
  // session was given: never ["memories"], where each read is a recall.
  on("session.memory_served", (p) => {
    const sid = sidOf(p);
    if (sid !== null) invalidate(["sessions", "knowledge", "recalls"], (q) => sameSession(q.queryKey[3], sid));
  });
  // What a capture does change under ["memories"], once the hooks that run
  // after session.captured have written it: how often each memory was injected,
  // and which commits cited one. A capture with no injection moves neither.
  const recallStatsGate = makeBurstGate(() =>
    invalidate(["memories"], (q) => showsRecallStats(q.queryKey)),
  );
  on("session.memory_recalls", (p) => {
    if (p.count === 0) return;
    recallStatsGate("");
    // The session's own recall lanes too: the ledger is written after
    // session.captured went out, so the reads that event started may have
    // answered without this capture's recalls, and a finished session has no
    // later event.
    const sid = sidOf(p);
    invalidateSession(["sessions", "card"], sid);
    invalidateSession(["session"], sid);
    markStale(
      ["sessions", "knowledge", "recalls"],
      (q) => sid === null || sameSession(q.queryKey[3], sid),
    );
  });
  on("session.memory_commits", () => invalidate(["memories", "committed-in"]));
  on("history.recorded", (p) => {
    const kb = kbOf(p);
    // Two senders. With an `id` a history row was inserted (#8). An "open"
    // without one inserted nothing: the person turned a page on the reader
    // surface, or marked a document read or unread. The state and percentage
    // of that document moved, and every Library row shows them, so all row
    // sets refresh, behind the churn gate because page turns come in series.
    if (p.kind === "open" && p.id === undefined) {
      docsGate(kb ?? "");
    } else if (p.kind === "open") {
      // OL IDEA2 — a new visit moves read-faceted Library shelves (`?read=…`,
      // incl. `changed`), and only those: refetching every open Library on
      // each visit is not worth one row's state. ["sinceVisit", …] is an
      // on-open answer that is deliberately not bridged.
      invalidate(kb ? ["docs", kb] : ["docs"], (q) => hasReadFacet(q.queryKey));
    }
    invalidate(kb ? ["readingProgress", kb] : ["readingProgress"]);
    // Resurface strip — a visit, page turn or mark moves the unfinished-read
    // term (the website's scroll/dwell grain has no SSE, #19).
    invalidate(kb ? ["resurface", kb] : ["resurface"]);
    // RL-track — so does the derived read-state of list entries; the
    // website's scroll/dwell-grain changes surface on the next such event or
    // list mutation by design. Invalidating a key
    // nobody holds is a no-op, so this is cheap when no list view is up.
    invalidate(["lists"]);
    invalidate(kb ? ["list", kb] : ["list"]);
    // W2.10 — a new visit/search/comment shifts today's density bucket.
    invalidate(kb ? ["calendar", kb] : ["calendar"]);
    // W3.C-b — and the canvas's `read` + `comment` lanes read the same
    // `history` rows (both are one `history_counts_by_day` scan server-side).
    invalidate(kb ? ["timeline", kb] : ["timeline"]);
  });
  // One capture landed. Everything here is scoped to its session (any part of
  // its chain); the aggregates over all captures follow behind their own gate.
  on("session.captured", (p) => {
    const kb = kbOf(p);
    const sid = sidOf(p);
    if (typeof p.artifact_id === "string") landingTranscripts.add(artifactKey(p));
    // W3.C-b — the canvas's `session` lane.
    invalidate(kb ? ["timeline", kb] : ["timeline"]);
    invalidate(["memories"], (q) => isSessionLens(q.queryKey, sid));
    // FUWEBOPEN — a mounted session page must see its capture land without
    // a reload: a live-only card (`capture_pending`, no capture row yet) is
    // answered a full card on the next read. A capture also moves the cards
    // that list this session: its parent and root count and list their
    // subagents, and the session it continues links to it. The event names all
    // three. The singular ["session", sid] detail bundle is held off while the
    // card is live-only and enabled by the full card, so it is refetched here
    // for a sid it already holds. Only a mounted entry refetches.
    if (sid === null) invalidate(["sessions", "card"]);
    else {
      const listed = [sid, p.parent_session_id, p.root_session_id, p.continued_from_session_id];
      invalidate(["sessions", "card"], (q) => listed.some((s) => sameSession(q.queryKey[2], s)));
    }
    invalidateSession(["session"], sid);
    // CONVRAIL — a landed capture changes the Conversation rail's rows.
    invalidateSession(["sessions", "conversation"], sid);
    // CVREFS — the Conversation view's file/commit link lists change only
    // when a capture lands (the files/commits tables are capture-derived), so
    // session.captured alone refreshes them; session.state deliberately does
    // not (it would refetch two lists on every working/waiting flip). Only a
    // mounted view (an active observer) refetches.
    invalidateSession(["sessions", "files"], sid);
    invalidateSession(["sessions", "commits"], sid);
    // A turn has ended: what it wrote in the folder of the terminal that is shown, and what is in its uploads. The
    // event names no terminal: the lists are on the page beside the reads of this session, or not at all.
    const shown = queryClient.getQueryCache().findAll({ queryKey: ["sessions", "conversation"], type: "active", predicate: (q) => sameSession(q.queryKey[2], sid) });
    if (shown.length > 0) invalidate(["term", "files"], (q) => q.queryKey[3] === "recent" || q.queryKey[3] === "up");
    // The pull requests an agent opened are read from its captures.
    invalidate(["term", "pulls"]);
    markStale(["sessions"], (q) => {
      const family = q.queryKey[1];
      // Which capture is a session's newest changes for its older ones too.
      if (family === "by-artifact") return kb === undefined || q.queryKey[2] === kb;
      // A list refetches itself (`useSessions`); this is for coming back to one
      // after a capture landed while it was not mounted.
      if (family === "list") return true;
      return (
        CAPTURE_AT_REST.has(family) &&
        (sid === null || q.queryKey.slice(2).some((part) => sameSession(part, sid)))
      );
    });
  });
  // The payload names an artifact, not a session, so every session read is
  // marked; the ones a page shows are refetched with the aggregates below.
  // The live list and the presence probe have their own polls.
  on("session.deleted", () =>
    markStale(["sessions"], (q) => q.queryKey[1] !== "live" && q.queryKey[1] !== "presence"),
  );
  // One gate for all of them: a capture lands at every agent turn end, and an
  // import lands them by the hundred.
  const aggregatesGate = makeBurstGate(() => {
    for (const key of CAPTURE_AGGREGATES) invalidate(key);
  });
  for (const t of ["session.captured", "session.deleted"]) {
    on(t, () => aggregatesGate(""));
  }
  // SL4 — kb-slate/1. `slate.updated {slug, seq, kind, id, topic, re, hide,
  // pin}` fires ONCE PER APPEND (routes/slates.rs emits it inside the
  // per-slug lock), and an append is a human or an agent typing a line —
  // human-paced, like board.updated/proposal.* above, so a DIRECT (un-gated)
  // invalidation is right and a burst gate would only add latency to the one
  // surface whose whole point is "what changed since you last looked".
  //
  // Three keys move on one append, and all three are invalidated by PREFIX:
  //   ["slates"]                  the list + the nav attention chip (an
  //                               append can flip a hand to acknowledged or
  //                               a take to contested, both of which are
  //                               counts on GET /api/slates)
  //   ["slate", slug]             the board (prefix — also hits the
  //                               per-topic entries ["slate", slug, topic])
  //   ["slate", slug, "history"]  the drawer, because a drop or a supersede
  //                               ADDS a row there at the same instant it
  //                               removes one from the board. It is a strict
  //                               EXTENSION of ["slate", slug], so the
  //                               prefix above already covers it — it is
  //                               named here so the ledger stays honest
  //                               about what the one call reaches.
  // A payload with no slug (a malformed or future event) falls back to the
  // whole ["slate"] prefix rather than silently invalidating nothing.
  on("slate.updated", (p) => {
    const slug = typeof p.slug === "string" ? p.slug : undefined;
    invalidate(["slates"]);
    invalidate(slug ? ["slate", slug] : ["slate"]);
    // A4 — an append changes the `slate` lane (head seq, posts) of the cards
    // on this slate; no lane of the ["session", sid] detail shows a slate.
    // Before the burst-gated ["changes"] call registered last below.
    // (`slate.deleted` deliberately does NOT carry this: a purge drops the
    // board's own entry, and no card names the purged slate's successor.)
    if (slug === undefined) invalidate(["sessions", "card"]);
    else invalidate(["sessions", "card"], (q) => cardNamesSlate(q, slug));
  });
  // `slate.deleted {slug}` — a purge (loopback-only). The board's own entry
  // is dropped along with the row; invalidating both keeps a stale board
  // from surviving its slate.
  on("slate.deleted", (p) => {
    const slug = typeof p.slug === "string" ? p.slug : undefined;
    invalidate(["slates"]);
    invalidate(slug ? ["slate", slug] : ["slate"]);
  });

  // W1.atlas — a cluster (re)label pass rides atlas recompute/recluster.
  // Both fire one completion event per manual click (not bursty like
  // artifact churn), so a direct invalidation is enough.
  for (const t of ["atlas.recompute.complete", "atlas.recluster.complete"]) {
    on(t, (p) => {
      const kb = kbOf(p);
      invalidate(kb ? ["atlasLabels", kb] : ["atlasLabels"]);
      // W3.M-c — the full-corpus point set shifts coords/cluster on the
      // same two completions.
      invalidate(kb ? ["atlasPoints", kb] : ["atlasPoints"]);
      // W3.F-c — and so does the operator-vs-machine comparison: the
      // sidecar didn't move, but the frame it is fitted onto did, so every
      // aligned position + distance is stale. Prefix match, so this hits
      // ["atlasField", kb, "disagreement"] (the sidecar entry itself is
      // unaffected by a recompute and just refetches identical bytes).
      invalidate(kb ? ["atlasField", kb] : ["atlasField"]);
    });
  }
  // W3.F-c — `atlas.field.updated {kb}`: one whole-document PUT, already
  // debounced client-side (AtlasView's place mode), so a direct un-gated
  // invalidation is enough — the same shape `board.updated` gets, for the
  // same reason (both are a JSON Canvas sidecar written at human pace).
  on("atlas.field.updated", (p) => {
    const kb = kbOf(p);
    invalidate(kb ? ["atlasField", kb] : ["atlasField"]);
  });
  // W3.T-c — `atlas.snapshot.recorded {kb, id, points}` fires once per
  // recompute/recluster that actually appended a frame (the daemon emits it
  // only when the newest frame id moved — routes/atlas.rs's
  // `emit_snapshot_recorded_if_new`), so it is at most as bursty as the two
  // completions above: a direct invalidation is enough. Both time-lapse keys
  // shift together — the list grows by one, and every cached frame body was
  // aligned against the PREVIOUS newest frame (the route's default
  // `align_to`), so those coordinates are now stale even though the stored
  // frames themselves are immutable.
  on("atlas.snapshot.recorded", (p) => {
    const kb = kbOf(p);
    invalidate(kb ? ["atlasHistory", kb] : ["atlasHistory"]);
    invalidate(kb ? ["atlasFrame", kb] : ["atlasFrame"]);
  });
  // Deliberately NOT bridged:
  //   ["sessions", "list", …] — useSessions owns its session.* wiring: a
  //                    fresh capture collapses pagination back to page 1, a
  //                    semantic this all-pages-refetch bridge can't express.
  //   ["note", …]    — useNote owns note.* for its open note: the
  //                    editor-dirty guard must suppress reconciles, and
  //                    that's per-editor state.
  //   stale anchors  — useStaleAnchors is event-SOURCED (live events
  //                    carry richer metadata than the cold-load), not
  //                    fetch-shaped server state.
  //   ["daycard", …] — AmbientRoute (`/ambient`) polls on a slow plain
  //                    timer instead (`refetchInterval`); it is an
  //                    explicitly ambient display, not a surface that
  //                    needs SSE-precise freshness.
  //   useLiveTail    — 3s visibility-gated poll of the live transcript
  //                    tail; component-owned by design (Tier-1 follow
  //                    mode), not server-state shaped for SSE invalidation.
  //   ["sessions","presence"] — 30s refetchInterval probe of
  //                    GET /api/sessions/presence (useSessionPresence);
  //                    deliberately interval-driven, not event-bridged.
  //   ["doclens", …] / ["doclensScorecard", …] — DCB W1.D, the FOURTH
  //                    documented #23 exception. kb-code is a SEPARATE
  //                    daemon with no wiring into kb's `sse` facade at all
  //                    (unlike sessions/note/staleAnchors above, which own
  //                    bespoke SSE wiring against kb's OWN bridge, this
  //                    query has no "own wiring" to speak of — only its
  //                    structural absence, same category as `["daycard",
  //                    …]`/useLiveTail/sessions-presence just above). Finite
  //                    staleTime (30s) + a manual refresh affordance next to
  //                    the rendered `resolved_unix` stand in for SSE-
  //                    precise freshness on a live git-tree read.
  //                    The reader's citation doors (useCodeDoors, OL IDEA6) are
  //                    a second observer of these same keys, with no refresh
  //                    of their own.
  //   ["slateGrounding", …] — SL7d/D29, the slate board's groundedness
  //                    captions. The SAME cross-daemon category as
  //                    ["doclens", …] just above (kb-code has no wiring into
  //                    kb's `sse` facade at all), with the same 30s
  //                    staleTime and `retry: false`; a failed fetch is an
  //                    honest `unknown` caption, never a retried guess.
  //   ["sinceVisit", kb, id] — OL IDEA2, the per-artifact "changed since
  //                    your last visit" answer (`useSinceVisit`). An ON-OPEN
  //                    answer: `staleTime: Infinity` + `refetchOnMount:
  //                    "always"` = one fetch per reader mount, no SSE
  //                    wiring. A change landing mid-visit already live-
  //                    reloads the page and shows next open; refetching on
  //                    artifact churn would flag the operator's own note
  //                    autosaves as changes on every save. (Its visit
  //                    signal reaches the docs shelves instead: see the
  //                    `history.recorded` handler's read-faceted ["docs"]
  //                    invalidation.)
  //   ["guestlog", ...] — GSPA1, the Guests board's activity feed
  //                    (`GET /api/guest/log`, `useGuestFeed`). Deliberately
  //                    NOT under ["guest"]: no `guest.updated` event and no
  //                    timer refetches it, so a row the operator is reading
  //                    does not move; new rows are announced as a count from
  //                    the overview's `head_seq` and loaded by an explicit
  //                    tap. The one exception is the whole-cache
  //                    invalidation after a gap in the event stream or a
  //                    daemon restart (`onResync`, a changed `started_at`),
  //                    which re-reads every active query, this feed
  //                    included: the events inside a gap are unknowable.
  //                    `gcTime: 0`, so leaving the board drops it.
  //   ["desk"] / ["desk", kb] — kb desk v2 (`GET /api/desk`, `useDesk`).
  //                    Joins this no-SSE-tie set: finite staleTime (60s) +
  //                    refetchOnWindowFocus, no new SSE kind. Handoffs are
  //                    ephemeral drafts whose freshness is a wall-clock
  //                    concern, not a live collaboration feed.

  // OL IDEA5 — the Front Page "since you left" strip. One burst gate (a
  // capture storm or a slate flurry refetches once per cooldown window), three
  // SUBSCRIPTIONS on kinds the bridge already handles above — registered last,
  // so every older handler's invalidations keep their order. Prefix match
  // reaches every ["changes", since] entry.
  const changesGate = makeBurstGate(() => invalidate(["changes"]));
  for (const t of ["session.captured", "session.link", "slate.updated", "slate.deleted"]) {
    on(t, () => changesGate(""));
  }

  // Gap: the events inside the gap are unknowable — every cached
  // server-state entry may be stale, so invalidate the world. Active
  // queries refetch; inactive ones refetch on next mount.
  offs.push(
    sse.onResync(() => {
      invalidateFromEvent(queryClient);
      // DISPCLEAN — named explicitly too: the board must resync at once on a
      // gap, never wait for the next dispatch.updated.
      invalidate(["dispatch"]);
      invalidate(["sessions", "card"]);
    }),
  );

  // DISPCLEAN — a daemon restart can come back with a ring that still covers
  // our cursor (no gap frame), or a refetch can fail inside the restart
  // window and leave the board on stale data. So every disconnected ->
  // connected flip re-reads the dispatch board and the session cards, and a
  // changed daemon identity (`started_at`) invalidates the whole cache.
  let sawDisconnect = false;
  let lastStartedAt: string | null = null;
  let alive = true;
  const checkIdentity = (resyncOnChange: boolean) => {
    fetchIdentity()
      .then((id) => {
        if (!alive) return;
        const changed =
          lastStartedAt !== null && id.started_at !== lastStartedAt;
        lastStartedAt = id.started_at;
        if (changed && resyncOnChange) invalidateFromEvent(queryClient);
      })
      .catch(() => {
        // Best effort: the next flip tries again.
      });
  };
  offs.push(
    sse.subscribe((s) => {
      const up =
        s.daemons.length > 0 && s.daemons.every((d) => d.phase !== "disconnected");
      if (!up) {
        sawDisconnect = true;
        return;
      }
      if (!sawDisconnect) return;
      sawDisconnect = false;
      // The first connect after boot lands here too: what is still loading for
      // the first time is fresh and needs no second read.
      const settled = (q: Query) => q.state.data !== undefined || q.state.fetchStatus === "idle";
      invalidate(["dispatch"], settled);
      invalidate(["sessions", "card"], settled);
      checkIdentity(true);
    }),
  );
  // The baseline is read a few seconds after boot (never inside the first
  // paint's request burst); a flip before it lands takes the baseline itself.
  const baselineTimer = setTimeout(() => checkIdentity(false), 3_000);
  offs.push(() => {
    alive = false;
    clearTimeout(baselineTimer);
  });

  return () => offs.forEach((off) => off());
}
