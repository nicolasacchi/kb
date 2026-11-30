// CONVRAIL — the Conversation tab of the terminal's right panel: one row per
// human turn of the terminal's bound session (prompt, final-answer excerpt,
// asks, commits), read from the capture-scoped `fields=conversation`
// projection. Derived and honest: freshness is "as of the last capture", never
// live. CONVPAGE adds paging back through the whole session (older pages are
// client state validated against the newest window), a find box over the
// LOADED excerpts, and a windowed list. All text is rendered as text nodes. No
// xterm import (registerTabs.ts keeps this out of the terminal chunk).

import { useEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import type { ConvRow } from "../../api/generated/ConvRow";
import { conversationKey, useConversation } from "../../hooks/useConversation";
import { clearPendingJump, hasPendingJump, usePendingJumpTick } from "../needs/pendingJump";
import { PresumedCaption } from "../BindingChip";
import { LOAD_ALL_CAP } from "./convPages";
import { useTermProject } from "../useTermProject";
import { useTermRail } from "./context";
import { useResend } from "./resend/useResend";
import { ConversationList, type ConvListHandle, type RowBookmarks } from "./ConversationList";
import { ConvFilterRow, ConvMetaRow, ConvPagerNotes, ConvSearchBar } from "./ConvPagerBar";
import { MAX_BOOKMARKS_PER_SESSION, useConvBookmarks } from "./convBookmarks";
import { matchIds, matchCountText, missingBookmarks, shownRows, stepMatch } from "./convSearch";
import { useConvPaging } from "./useConvPaging";
import { CONV_FILTERS, LIVE_CAPTURE_HINT, freshnessText, jumpHref, type ConvFilter } from "./conversationRows";
import "./conversationRail.css";

export function ConversationRail(): ReactElement {
  const { sid, termId, harness, presumed } = useTermRail();
  const qc = useQueryClient();
  // BINDFIX: the detail (jump links) is read only once the card says captured; the queue project of
  // a presumed binding is the terminal's own cwd, never the guessed session's. /view is fetched
  // only for a captured session: a live-only (capture_pending) one has none and would 404.
  const { detail, project, state: bound, failed } = useTermProject();
  const q = useConversation(bound === "captured" ? sid : undefined);
  const resend = useResend({ termId, harness, sid, projectSlug: project, presumed });
  const note = presumed ? <PresumedCaption className="kb-convrail__hint" /> : null;
  const paging = useConvPaging(sid, q.data);
  const [filter, setFilter] = useState<ConvFilter>("all");
  const [mine, setMine] = useState(false);
  const [query, setQuery] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const [hintOpen, setHintOpen] = useState(false);
  const [bmCursor, setBmCursor] = useState<string | null>(null);
  // CONV2: bookmarks are browser-local and keyed on the VERIFIED session id; a presumed binding's
  // guessed sid never gets a star, a filter pill or a storage key.
  const bmEnabled = !presumed && !!sid;
  const bookmarks = useConvBookmarks(sid, bmEnabled);
  const bookmarkToggle = bookmarks.toggle;
  const [pinned, setPinned] = useState<string | null>(null);
  const [now, setNow] = useState<number>(() => Date.now());
  const listRef = useRef<ConvListHandle | null>(null);
  const jumpTick = usePendingJumpTick();

  const effFilter: ConvFilter = filter === "bookmarks" && !bmEnabled ? "all" : filter;
  const shown = useMemo<ConvRow[]>(() => shownRows(paging.rows, effFilter, bookmarks.set), [paging.rows, effFilter, bookmarks.set]);
  const ids = useMemo(() => matchIds(shown, query, mine), [shown, query, mine]);
  const idSet = useMemo(() => new Set(ids), [ids]);
  const currentId = pinned !== null && idSet.has(pinned) ? pinned : (ids[0] ?? null);

  // The current match scrolls into view when it changes (typing, next/prev);
  // pinning it keeps it from moving while older matches load in front of it.
  useEffect(() => {
    if (currentId === null) return;
    if (pinned !== currentId) setPinned(currentId);
    listRef.current?.scrollToId(currentId, "center");
    // `pinned` is the effect's own output, not a trigger.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [currentId]);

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
  const bmIds = useMemo(() => (bmEnabled ? shown.filter((r) => bookmarks.set.has(r.id)).map((r) => r.id) : []), [shown, bookmarks.set, bmEnabled]);
  const onBmStep = (dir: 1 | -1): void => {
    if (bmIds.length === 0) return;
    const next = stepMatch(bmIds.length, bmCursor === null ? -1 : bmIds.indexOf(bmCursor), dir);
    if (next < 0) return;
    setBmCursor(bmIds[next]);
    listRef.current?.scrollToId(bmIds[next], "center");
  };
  const rowBookmarks = useMemo<RowBookmarks | null>(
    () => (bmEnabled ? { has: (id) => bookmarks.set.has(id), cursor: bmCursor !== null && bookmarks.set.has(bmCursor) ? bmCursor : null, toggle: (id) => void bookmarkToggle(id) } : null),
    [bmEnabled, bookmarks.set, bookmarkToggle, bmCursor],
  );
  const onSearchToggle = (): void => {
    if (searchOpen || query !== "") {
      setSearchOpen(false);
      onQuery("");
    } else {
      setSearchOpen(true);
    }
  };

  // CONVNEED: a jump request from the needs-you banner scrolls to and focuses
  // the pending row once rows are rendered. The row is found by DATA (the
  // pending ask on a held row), so a windowed list that has not mounted it
  // still works. A non-ready state leaves the request alive only while a
  // capture may still land (loading); a terminal state (none/empty/error) or a
  // missing pending row clears it.
  useEffect(() => {
    if (!hasPendingJump()) return;
    const ready = q.data?.kind === "ok" && paging.rows.length > 0;
    if (!ready) {
      if (!q.isPending) clearPendingJump();
      return;
    }
    const pending = shown.find((r) => r.asks.some((a) => a.pending));
    if (!pending) {
      if (filter !== "all") {
        setFilter("all");
        return;
      }
      clearPendingJump();
      return;
    }
    clearPendingJump();
    listRef.current?.focusRow(pending.id);
  }, [jumpTick, q.data, q.isPending, filter, shown, paging.rows.length]);

  // A local re-render tick for the freshness caption: a timer, never a fetch.
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(t);
  }, []);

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

  const { conversation, kb } = q.data;
  if (paging.rows.length === 0) {
    return (
      <div className="kb-convrail" data-testid="conv-rail">
        <StateCard kind="empty" size="inline" title="No turns yet" />
        {note}
      </div>
    );
  }
  const stale = q.isError;
  const missing = missingBookmarks(paging.rows, bookmarks.ids);
  const rel = detail?.source_relative;
  const hrefFor = (r: ConvRow): string | null => (rel && kb ? jumpHref(kb, rel, r.id) : null);

  return (
    <div className="kb-convrail" data-testid="conv-rail">
      {note}
      <div className="kb-convrail__bar">
        <ConvFilterRow
          filters={CONV_FILTERS.filter((f) => f !== "bookmarks" || bmEnabled)}
          filter={effFilter}
          onFilter={setFilter}
          bookmarkCount={bookmarks.ids.length}
          mine={mine}
          onMine={setMine}
          searchOpen={searchOpen || query !== ""}
          onSearchToggle={onSearchToggle}
        />
        {searchOpen || query !== "" ? (
          <ConvSearchBar
            paging={paging}
            query={query}
            onQuery={onQuery}
            count={ids.length}
            countText={matchCountText(ids.length, currentIdx)}
            onStep={onStep}
            focusOnMount={searchOpen}
          />
        ) : null}
        <ConvMetaRow
          paging={paging}
          fresh={freshnessText(conversation.capture_gen, now)}
          onFirst={() => {
            void paging.jumpFirst().then((ok) => {
              if (ok) listRef.current?.scrollEdge("top");
            });
          }}
          onLatest={() => listRef.current?.scrollEdge("bottom")}
          bookmarkNav={bmIds.length > 0 ? { onStep: onBmStep } : null}
          hintOpen={hintOpen}
          onHintToggle={() => setHintOpen((v) => !v)}
        />
        {hintOpen ? <p className="kb-convrail__hint">{LIVE_CAPTURE_HINT}</p> : null}
        <ConvPagerNotes paging={paging} />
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
        {effFilter === "bookmarks" && missing.length > 0 ? (
          <p className="kb-convrail__hint" data-testid="conv-bm-missing">
            {`${missing.length} bookmarked turn${missing.length === 1 ? "" : "s"} not loaded`}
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
        <StateCard
          kind="empty"
          size="inline"
          title={effFilter === "bookmarks" ? "No bookmarked turns" : "No matching turns"}
          actions={[{ label: "Show all", key: "show-all", onClick: () => setFilter("all") }]}
        />
      ) : (
        <ConversationList
          ref={listRef}
          rows={shown}
          hrefFor={hrefFor}
          resend={resend}
          mine={mine}
          matches={idSet}
          current={currentId}
          bookmarks={rowBookmarks}
        />
      )}
    </div>
  );
}
