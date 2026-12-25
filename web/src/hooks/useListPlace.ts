import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import type { Virtualizer } from "@tanstack/react-virtual";
import { offsetInPage } from "../lib/pageScroller";

const PREFIX = "kb:row-at:";

/**
 * Where a reader was: a row and how far it stood above the top edge. A pixel offset would not do. Only the rows that
 * were drawn have a measured height, so after a return the same offset is another row.
 */
type Place = {
  row: string;
  index: number;
  past: number;
  /** How many rows were loaded: a return loads up to as many, never more. */
  loaded: number;
};

function readPlace(slot: string): Place | null {
  try {
    const p = JSON.parse(sessionStorage.getItem(PREFIX + slot) ?? "null") as Place | null;
    return p && [p.index, p.past, p.loaded].every(Number.isFinite) ? p : null;
  } catch {
    return null;
  }
}

export type ListPlaceOptions = {
  /** The full address of the list: every filter and order keeps its own place. */
  slot: string;
  /** False while the rows still belong to another address. */
  ready: boolean;
  rowKeys: readonly string[];
  virtualizer: Virtualizer<HTMLElement, HTMLDivElement>;
  listRef: RefObject<HTMLElement | null>;
  scroller: () => HTMLElement | null;
  hasMore: boolean;
  loadMore: () => void;
};

/**
 * Brings a list that loads page by page back to the row it was left at, in place of `useScrollRestoration`. Rows that
 * are not in the cache any more are loaded again first. A new address starts at the top.
 */
export function useListPlace({
  slot,
  ready,
  rowKeys,
  virtualizer,
  listRef,
  scroller,
  hasMore,
  loadMore,
}: ListPlaceOptions): void {
  const shown = useRef<string | null>(null);
  const goal = useRef<Place | null>(null);
  const keys = useRef(rowKeys);

  useLayoutEffect(() => {
    if (shown.current === slot) return;
    if (shown.current === null) goal.current = readPlace(slot);
    else {
      goal.current = null;
      const el = scroller();
      if (el) el.scrollTop = 0;
    }
    shown.current = slot;
  }, [slot, scroller]);

  useLayoutEffect(() => {
    keys.current = rowKeys;
    const place = goal.current;
    if (!place || !ready) return;
    let at = rowKeys.indexOf(place.row);
    if (at < 0) {
      if (hasMore && rowKeys.length < place.loaded) {
        loadMore();
        return;
      }
      // The row is gone: what stands in its place now.
      at = Math.min(place.index, rowKeys.length - 1);
    }
    goal.current = null;
    const el = scroller();
    const item = virtualizer.measurementsCache[at];
    if (!el || !listRef.current || !item) return;
    const start = item.start - virtualizer.options.scrollMargin;
    el.scrollTop = offsetInPage(listRef.current, el) + start + place.past;
  }, [ready, rowKeys, hasMore, loadMore, scroller, virtualizer, listRef]);

  // Whoever moves the list while its rows are still loading has chosen another place.
  useEffect(() => {
    const el = scroller();
    if (!el) return;
    const forget = () => {
      goal.current = null;
    };
    const events = ["wheel", "touchmove", "keydown"] as const;
    for (const e of events) el.addEventListener(e, forget, { passive: true });
    return () => {
      for (const e of events) el.removeEventListener(e, forget);
    };
  }, [scroller]);

  useLayoutEffect(() => {
    const el = scroller();
    if (!el || !ready) return;
    // Remembered as it moves: when the page goes away the element may be gone first. A visit that never scrolled keeps
    // what was stored.
    let top: number | null = null;
    const onScroll = () => {
      top = el.scrollTop;
    };
    const store = () => {
      if (top === null || goal.current) return;
      const item = top > 0 ? virtualizer.getVirtualItemForOffset(top) : undefined;
      if (!item) {
        sessionStorage.removeItem(PREFIX + slot);
        return;
      }
      const place: Place = {
        row: keys.current[item.index] ?? "",
        index: item.index,
        past: Math.round(top - item.start),
        loaded: keys.current.length,
      };
      sessionStorage.setItem(PREFIX + slot, JSON.stringify(place));
    };
    el.addEventListener("scroll", onScroll, { passive: true });
    window.addEventListener("pagehide", store);
    return () => {
      el.removeEventListener("scroll", onScroll);
      window.removeEventListener("pagehide", store);
      store();
    };
  }, [slot, ready, scroller, virtualizer]);
}
