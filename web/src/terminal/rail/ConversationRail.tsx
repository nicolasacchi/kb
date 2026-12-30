// CONVRAIL — the Conversation tab of the terminal's right panel: one row per
// human turn of the terminal's bound session (prompt, final-answer excerpt,
// asks, commits), read from the capture-scoped `fields=conversation`
// projection. Derived and honest: freshness is "as of the last capture", never
// live. CONVPAGE adds paging back through the whole session (older pages are
// client state validated against the newest window), a find box and a windowed
// list. CONV3: find asks the server over the WHOLE session when turns are not
// loaded (and says what it searched), turns can carry browser-local notes. All text is rendered as text nodes. No
// xterm import (registerTabs.ts keeps this out of the terminal chunk).

import { useCallback, useEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import type { ConvRow } from "../../api/generated/ConvRow";
import { conversationKey, useConversation } from "../../hooks/useConversation";
import { normalizeFindQuery, useConvFind } from "../../hooks/useConvFind";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { toast } from "../../lib/toast";
import { surelyAsks } from "../needs/askFacts";
import { pendingTurn } from "../needs/needsYou";
import { clearPendingJump, hasPendingJump, missPendingJump, usePendingJumpTick } from "../needs/pendingJump";
import { PresumedCaption } from "../BindingChip";
import { LOAD_ALL_CAP } from "./convPages";
import { useDraft } from "../drafts";
import { goToNewText, newSince, sinceAboveText, sinceText, useVisit } from "../looked";
import { useTermProject } from "../useTermProject";
import { PausedBanner } from "../pause/PausedBanner";
import { useTermRail } from "./context";
import { useResend, type ResendApi } from "./resend/useResend";
import { ConversationList, NOTE_CAP_MESSAGE, type ConvListHandle, type RowBookmarks, type RowNotes } from "./ConversationList";
import { ConvFindCaption, ConvFindResults, type FindCaption } from "./ConvFindPanel";
import { ConvDetails, ConvFilterRow, ConvMetaRow, ConvOlder, ConvPagerNotes, ConvSearchBar } from "./ConvPagerBar";
import { edgeOf, inOrder, readConvOrder, setConvOrder, useConvOrder } from "./convOrder";
import { MAX_BOOKMARKS_PER_SESSION, useConvBookmarks } from "./convBookmarks";
import { MAX_NOTES_PER_SESSION, useConvNotes } from "./convNotes";
import { matchIds, matchCountText, mergeFindHits, missingBookmarks, shownRows, stepMatch } from "./convSearch";
import { useConvPaging } from "./useConvPaging";
import { makeCopyAnswer } from "./convAnswer";
import { CONV_FILTERS, freshnessText, jumpHref, type ConvFilter } from "./conversationRows";
import "./conversationRail.css";

/** Said when the capture has no turn that asks what the agent asks now. */
export const ASKED_IN_TERMINAL = "The question is in the terminal";

export function ConversationRail(): ReactElement {
  const { sid, termId, harness, presumed } = useTermRail();
  const qc = useQueryClient();
  // BINDFIX: the detail (jump links) is read only once the card says captured; the queue project of
  // a presumed binding is the terminal's own cwd, never the guessed session's. /view is fetched
  // only for a captured session: a live-only (capture_pending) one has none and would 404.
  const { detail, project, state: bound, failed } = useTermProject();
  const q = useConversation(bound === "captured" ? sid : undefined);
  // `useResend` answers a fresh object every render. The rows are memoised, so they get one that
  // changes only when one of its fields does (its callbacks are already stable).
  const sent = useResend({ termId, harness, sid, projectSlug: project, presumed });
  const sendCaption = sent.state.ok ? null : sent.state.caption;
  const { busy: sendBusy, project: sendProject, phone, note: sendNote, pastePrompt, pasteExcerpt, saveToQueue } = sent;
  const resend = useMemo<ResendApi>(
    () => ({
      state: sendCaption === null ? { ok: true } : { ok: false, caption: sendCaption },
      busy: sendBusy,
      project: sendProject,
      phone,
      note: sendNote,
      pastePrompt,
      pasteExcerpt,
      saveToQueue,
    }),
    [sendCaption, sendBusy, sendProject, phone, sendNote, pastePrompt, pasteExcerpt, saveToQueue],
  );
  const note = presumed ? <PresumedCaption className="kb-convrail__hint" /> : null;
  const paging = useConvPaging(sid, q.data);
  const [filter, setFilter] = useState<ConvFilter>("all");
  const [mine, setMine] = useState(false);
  const [query, setQuery] = useDraft(termId, "conversation-find");
  const [searchOpen, setSearchOpen] = useState(false);
  const [hintOpen, setHintOpen] = useState(false);
  const [bmCursor, setBmCursor] = useState<string | null>(null);
  // CONV2: bookmarks are browser-local and keyed on the VERIFIED session id; a presumed binding's
  // guessed sid never gets a star, a filter pill or a storage key.
  const bmEnabled = !presumed && !!sid;
  const bookmarks = useConvBookmarks(sid, bmEnabled);
  const bookmarkToggle = bookmarks.toggle;
  // CONV3: notes follow the bookmark rule (verified sid only, browser-local); the Bookmarks pill is
  // "starred OR noted".
  const notes = useConvNotes(sid, bmEnabled);
  const marked = useMemo<ReadonlySet<string>>(
    () => (notes.ids.length === 0 ? bookmarks.set : new Set<string>([...bookmarks.ids, ...notes.ids])),
    [bookmarks.set, bookmarks.ids, notes.ids],
  );
  // CONVCOPY: on-demand full answer, only for a captured binding and the sid the rows were read with.
  const copyAnswer = useMemo(() => (bound === "captured" && sid ? makeCopyAnswer(qc, sid) : undefined), [qc, bound, sid]);
  const [pinned, setPinned] = useState<string | null>(null);
  const [now, setNow] = useState<number>(() => Date.now());
  const listRef = useRef<ConvListHandle | null>(null);
  const jumpTick = usePendingJumpTick();
  // The turn that asks what the live row says is asked now, by the bar's own rule (`needsYou.ts`). A capture keeps
  // a question open that was answered since: such a turn is not marked, and no jump goes there.
  const liveRow = useLiveSessions().rows.find((r) => r.session_id === sid);
  const newest = q.data?.kind === "ok" ? q.data.conversation : null;
  const pendingId = useMemo(() => (presumed || !surelyAsks(liveRow) ? null : (pendingTurn(liveRow, newest)?.rowId ?? null)), [presumed, liveRow, newest]);
  const order = useConvOrder();

  const effFilter: ConvFilter = filter === "bookmarks" && !bmEnabled ? "all" : filter;
  const shown = useMemo<ConvRow[]>(() => shownRows(paging.rows, effFilter, marked), [paging.rows, effFilter, marked]);
  // Everything that follows the screen (the list, find, bookmark stepping) reads `drawn`; `shown` stays oldest first.
  const drawn = useMemo(() => inOrder(shown, order), [shown, order]);
  // What is new since the operator last looked (`looked.ts`). The line stands at the first new turn the filter shows:
  // before it, or after it when the newest are on top, so that all the new ones are on one side of it.
  const visit = useVisit(bmEnabled ? sid : undefined);
  const since = useMemo(() => newSince(paging.rows, visit, !paging.allHeld, "prompt"), [paging.rows, visit, paging.allHeld]);
  const line = useMemo(() => {
    if (since === null || since.id === null) return null;
    const first = paging.rows.findIndex((r) => r.id === since.id);
    const fresh = new Set(paging.rows.slice(first, first + since.count).map((r) => r.id));
    const at = shown.find((r) => fresh.has(r.id));
    return at === undefined ? null : { id: at.id, text: (order === "newest" ? sinceAboveText : sinceText)(since.count, "prompt") };
  }, [since, paging.rows, shown, order]);
  const shownIds = useMemo(() => new Set(shown.map((r) => r.id)), [shown]);
  const clientIds = useMemo(() => matchIds(drawn, query, mine, notes.notes), [drawn, query, mine, notes.notes]);
  // CONV3: with turns not loaded the find asks the server over the whole session (Mine only = prompt
  // text only); with every turn held it stays client-side over the loaded excerpts.
  const queryOn = query.trim() !== "";
  const serverFind = useConvFind(sid, query, mine, bound === "captured" && q.data?.kind === "ok" && !paging.allHeld, order === "newest");
  const serverResult = serverFind.status === "ok" ? serverFind.result : undefined;
  const serverBlock = serverResult?.kind === "ok" ? serverResult.find : null;
  const lane: FindCaption["lane"] | null = !queryOn
    ? null
    : paging.allHeld
      ? "client"
      : normalizeFindQuery(query).length < 2
        ? "short"
        : serverFind.status === "pending"
          ? "pending"
          : serverBlock
            ? "server"
            : "error";
  const hits = useMemo(
    () => (lane === "server" && serverBlock ? inOrder(mergeFindHits(serverBlock.matches, notes.notes, query, paging.rows), order) : []),
    [lane, serverBlock, notes.notes, query, paging.rows, order],
  );
  const ids = useMemo(
    () => (lane === "server" ? hits.map((h) => h.id) : lane === "pending" ? [] : clientIds),
    [lane, hits, clientIds],
  );
  const idSet = useMemo(() => new Set(ids), [ids]);
  const currentId = pinned !== null && idSet.has(pinned) ? pinned : (ids[0] ?? null);

  // The current match scrolls into view when it changes (typing, next/prev) or the list is turned over;
  // pinning it keeps it from moving while older matches load in front of it.
  useEffect(() => {
    if (currentId === null) return;
    if (pinned !== currentId) setPinned(currentId);
    listRef.current?.scrollToId(currentId, "center");
    // `pinned` is the effect's own output, not a trigger.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [currentId, order]);

  const onQuery = (v: string): void => {
    setQuery(v);
    setPinned(null);
  };
  const onStep = (dir: 1 | -1): void => {
    if (ids.length === 0) return;
    const at = currentId === null ? -1 : ids.indexOf(currentId);
    const next = stepMatch(ids.length, at, dir);
    if (next < 0) return;
    const id = ids[next];
    setPinned(id);
    listRef.current?.scrollToId(id, "center");
  };
  const currentIdx = currentId === null ? -1 : ids.indexOf(currentId);

  // CONV2: bookmark stepping walks the bookmarked rows currently in the list, in list order, wrapping.
  const bmIds = useMemo(() => (bmEnabled ? drawn.filter((r) => marked.has(r.id)).map((r) => r.id) : []), [drawn, marked, bmEnabled]);
  const onBmStep = (dir: 1 | -1): void => {
    if (bmIds.length === 0) return;
    const next = stepMatch(bmIds.length, bmCursor === null ? -1 : bmIds.indexOf(bmCursor), dir);
    if (next < 0) return;
    setBmCursor(bmIds[next]);
    listRef.current?.scrollToId(bmIds[next], "center");
  };
  // The cursor is resolved here so a step that lands nowhere new leaves the rows' props equal.
  const rowCursor = bmCursor !== null && marked.has(bmCursor) ? bmCursor : null;
  const rowBookmarks = useMemo<RowBookmarks | null>(
    () => (bmEnabled ? { has: (id) => bookmarks.set.has(id), cursor: rowCursor, toggle: (id) => void bookmarkToggle(id) } : null),
    [bmEnabled, bookmarks.set, bookmarkToggle, rowCursor],
  );
  const rowNotes = useMemo<RowNotes | null>(
    () => (bmEnabled ? { get: (id) => notes.notes[id], save: notes.save, remove: notes.remove } : null),
    [bmEnabled, notes.notes, notes.save, notes.remove],
  );
  const onShowHit = (id: string): void => {
    setPinned(id);
    listRef.current?.scrollToId(id, "center");
  };
  const onSince = (): void => {
    if (line !== null) listRef.current?.scrollToId(line.id, "center");
    // Older than what is loaded: to the oldest turn there is, the nearest to it.
    else listRef.current?.scrollEdge(edgeOf("oldest", order));
  };
  const onSearchToggle = (): void => {
    if (searchOpen || query !== "") {
      setSearchOpen(false);
      onQuery("");
    } else {
      setSearchOpen(true);
    }
  };

  // CONVNEED: a jump request scrolls to and focuses the turn that asks once rows are rendered. The row is found
  // by DATA, so a windowed list that has not mounted it still works. The request waits only while the conversation
  // is being read. Without such a turn it is never dropped in silence: it says where the question is, and what was
  // opened for it is put back (`missPendingJump`). The filter is turned off only for a turn that it hides.
  const loading = bound === "captured" ? q.isPending : bound === "unknown" && !failed;
  useEffect(() => {
    if (!hasPendingJump(Date.now(), termId)) return;
    if (pendingId === null) {
      if (loading) return;
      toast.info(ASKED_IN_TERMINAL);
      missPendingJump();
      return;
    }
    if (!shownIds.has(pendingId)) {
      // Not among the held turns yet: they take the newest window in on the next render.
      if (paging.rows.some((r) => r.id === pendingId)) setFilter("all");
      return;
    }
    clearPendingJump();
    listRef.current?.focusRow(pendingId);
  }, [jumpTick, termId, pendingId, loading, shownIds, paging.rows]);

  // A local re-render tick for the freshness caption: a timer, never a fetch.
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(t);
  }, []);

  // The reader links: stable while the capture's path and corpus are, so the tick above (which
  // re-renders this component, not the list) hands the list the same function.
  const rel = detail?.source_relative;
  const kb = q.data?.kind === "ok" ? q.data.kb : "";
  const hrefForId = useCallback((id: string): string | null => (rel && kb ? jumpHref(kb, rel, id) : null), [rel, kb]);
  const hrefFor = useCallback((r: ConvRow): string | null => hrefForId(r.id), [hrefForId]);

  const { allHeld, busy: pagingBusy, progress, message, messageOf, loadEarlier, cancel } = paging;
  // Memoised like every prop of the list: the tick above leaves it alone.
  const older = useMemo(
    () =>
      allHeld ? null : (
        <ConvOlder
          busy={pagingBusy}
          progress={progress}
          message={messageOf === "earlier" ? message : null}
          onLoad={loadEarlier}
          onCancel={cancel}
        />
      ),
    [allHeld, pagingBusy, progress, message, messageOf, loadEarlier, cancel],
  );

  if (!sid) {
    return (
      <div className="kb-convrail" data-testid="conv-rail">
        <StateCard
          kind="empty"
          size="inline"
          title="No session linked yet"
          reason="A session appears here once the harness reports in for this terminal."
        />
      </div>
    );
  }
  if (bound === "pending") {
    return (
      <div className="kb-convrail" data-testid="conv-rail">
        <StateCard
          kind="empty"
          size="inline"
          title="No capture yet"
          reason="Appears after the first capture"
        />
        {note}
      </div>
    );
  }
  if (bound === "unknown" && failed) {
    return (
      <div className="kb-convrail" data-testid="conv-rail">
        <StateCard kind="degraded" size="inline" title="Could not load the conversation" />
        {note}
      </div>
    );
  }
  if (q.isPending) {
    return (
      <div className="kb-convrail" data-testid="conv-rail">
        <StateCard kind="loading" size="inline" title="Loading conversation" />
      </div>
    );
  }
  if (!q.data) {
    return (
      <div className="kb-convrail" data-testid="conv-rail">
        <StateCard
          kind="degraded"
          size="inline"
          title="Could not load the conversation"
          actions={[
            {
              label: "Retry",
              key: "retry",
              onClick: () => void qc.invalidateQueries({ queryKey: conversationKey(sid) }),
            },
          ]}
        />
      </div>
    );
  }
  if (q.data.kind === "none") {
    return (
      <div className="kb-convrail" data-testid="conv-rail">
        <StateCard
          kind="empty"
          size="inline"
          title="No capture yet"
          reason="Appears after the first capture"
        />
        {note}
      </div>
    );
  }

  const { conversation } = q.data;
  if (paging.rows.length === 0) {
    return (
      <div className="kb-convrail" data-testid="conv-rail">
        <StateCard kind="empty" size="inline" title="No turns yet" />
        {note}
      </div>
    );
  }
  const stale = q.isError;
  const missing = missingBookmarks(paging.rows, notes.ids.length === 0 ? bookmarks.ids : Array.from(marked));
  const findCaption: FindCaption | null =
    lane === null
      ? null
      : {
          lane,
          loaded: paging.loaded,
          total: paging.total,
          matches: serverBlock ? serverBlock.total_matches + hits.filter((h) => h.field === "note").length : 0,
          showing: serverBlock?.truncated ? serverBlock.matches.length : null,
          promptOnly: mine,
          end: order,
        };

  return (
    <div className="kb-convrail" data-testid="conv-rail">
      {note}
      <PausedBanner termId={termId} />
      <div className="kb-convrail__bar">
        <ConvFilterRow
          filters={CONV_FILTERS.filter((f) => f !== "bookmarks" || bmEnabled)}
          filter={effFilter}
          onFilter={setFilter}
          bookmarkCount={marked.size}
          noted={notes.ids.length > 0}
          mine={mine}
          onMine={setMine}
          searchOpen={searchOpen || query !== ""}
          onSearchToggle={onSearchToggle}
        />
        {searchOpen || query !== "" ? (
          <ConvSearchBar
            query={query}
            onQuery={onQuery}
            count={ids.length}
            countText={lane === "pending" ? "Searching…" : matchCountText(ids.length, currentIdx)}
            onStep={onStep}
            focusOnMount={searchOpen}
          />
        ) : null}
        {findCaption ? <ConvFindCaption caption={findCaption} /> : null}
        {lane === "server" ? (
          <ConvFindResults hits={hits} current={currentId} hrefForId={hrefForId} isShown={(id) => shownIds.has(id)} onShow={onShowHit} />
        ) : null}
        <ConvMetaRow
          paging={paging}
          fresh={freshnessText(conversation.capture_gen, now)}
          onFirst={() => {
            void paging.jumpFirst().then((ok) => {
              // Read now: the list may have been turned over while the turns came.
              if (ok) listRef.current?.scrollEdge(edgeOf("oldest", readConvOrder()));
            });
          }}
          onLatest={() => listRef.current?.scrollEdge(edgeOf("newest", order))}
          order={order}
          onOrder={setConvOrder}
          bookmarkNav={bmIds.length > 0 ? { onStep: onBmStep } : null}
          hintOpen={hintOpen}
          onHintToggle={() => setHintOpen((v) => !v)}
        />
        {hintOpen ? <ConvDetails order={order} onOrder={setConvOrder} /> : null}
        <ConvPagerNotes paging={paging} />
        {since !== null && (since.id === null || line !== null) ? (
          <button type="button" className="kb-convrail__btn kb-convrail__sincego" data-testid="conv-jump-since" onClick={onSince}>
            {goToNewText(since, "prompt", order === "newest" ? "oldest" : "first")}
          </button>
        ) : null}
        {stale ? (
          <p className="kb-convrail__hint" data-testid="conv-stale" role="status">
            Refresh failed; showing the last loaded turns.
          </p>
        ) : null}
        {resend.state.ok ? null : (
          <p className="kb-convrail__hint" data-testid="conv-resend-why">
            {resend.state.caption}
          </p>
        )}
        {bookmarks.atCap ? (
          <p className="kb-convrail__hint kb-convrail__hint--warn" data-testid="conv-bm-cap">
            {`Bookmark limit reached (${MAX_BOOKMARKS_PER_SESSION} per session): remove one to add another.`}
          </p>
        ) : null}
        {notes.count >= MAX_NOTES_PER_SESSION ? (
          <p className="kb-convrail__hint kb-convrail__hint--warn" data-testid="conv-note-cap">
            {`${NOTE_CAP_MESSAGE}: delete one to add another.`}
          </p>
        ) : null}
        {effFilter === "bookmarks" && missing.length > 0 ? (
          <p className="kb-convrail__hint" data-testid="conv-bm-missing">
            {`${missing.length} ${notes.ids.length > 0 ? "bookmarked or noted" : "bookmarked"} turn${missing.length === 1 ? "" : "s"} not loaded`}
            {paging.allHeld ? (
              " (not in this session's current turns)"
            ) : (
              <>
                {" "}
                <button
                  type="button"
                  className="kb-convrail__btn"
                  data-testid="conv-bm-load-all"
                  disabled={paging.busy !== null}
                  title={paging.total > LOAD_ALL_CAP ? `Stops at ${LOAD_ALL_CAP.toLocaleString("en-US")} turns` : undefined}
                  onClick={paging.loadAll}
                >
                  Load all
                </button>
              </>
            )}
          </p>
        ) : null}
      </div>
      {shown.length === 0 ? (
        <>
          <StateCard
            kind="empty"
            size="inline"
            title={effFilter === "bookmarks" ? "No bookmarked turns" : "No matching turns"}
            actions={[{ label: "Show all", key: "show-all", onClick: () => setFilter("all") }]}
          />
          {older}
        </>
      ) : (
        <ConversationList
          // Another session opens at its own top.
          key={sid}
          ref={listRef}
          termId={termId}
          rows={drawn}
          pendingId={pendingId}
          newestFirst={order === "newest"}
          older={older}
          hrefFor={hrefFor}
          resend={resend}
          mine={mine}
          matches={idSet}
          current={currentId}
          bookmarks={rowBookmarks}
          notes={rowNotes}
          copyAnswer={copyAnswer}
          line={line}
        />
      )}
    </div>
  );
}
