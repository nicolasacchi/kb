// The rows of one list, however long. Only those near the window are in the page; the list is as tall as if all of
// them were. Its next page is asked for a little before the end.

import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FocusEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { defaultRangeExtractor, type Range as RowRange } from "@tanstack/react-virtual";
import { rovingIndex } from "@kb/ui/rowKeys";
import type { RecallHit } from "../../api/client";
import { useListPlace } from "../../hooks/useListPlace";
import { usePageVirtualizer } from "../../hooks/usePageVirtualizer";
import { pageScroller } from "../../lib/pageScroller";

/** The next page is asked for when this many rows or fewer are left below the window: a screen and a half. */
const NEAR_END_ROWS = 20;
/** What an undrawn row is taken to measure; the same as `--memrow-h`. */
export const ROW_PX = { desktop: 52, phone: 60 };

export default function MemoryList({
  rows,
  address,
  phone,
  refreshing,
  hasMore,
  loadMore,
  drawRow,
}: {
  rows: RecallHit[];
  /** The full address of the list: every filter and order keeps its own place. */
  address: string;
  phone: boolean;
  /** The rows are those of the filter before this one. */
  refreshing: boolean;
  hasMore: boolean;
  loadMore: () => void;
  drawRow: (h: RecallHit, key: string, isStop: boolean) => ReactNode;
}) {
  const listRef = useRef<HTMLDivElement | null>(null);
  const rowKeys = useMemo(() => rows.map((h) => `${h.kb}:${h.id}`), [rows]);
  // The list is one tab stop: arrows move between the memories, Tab goes on through the controls of the one that has
  // the focus.
  const [focusKey, setFocusKey] = useState<string | null>(null);
  const focusAt = useMemo(() => (focusKey === null ? -1 : rowKeys.indexOf(focusKey)), [rowKeys, focusKey]);
  // The row with the focus stays in the page wherever the reader scrolls, or the keyboard would lose its place.
  const rangeExtractor = useCallback(
    (range: RowRange) => {
      const drawn = defaultRangeExtractor(range);
      return focusAt < 0 || drawn.includes(focusAt) ? drawn : [...drawn, focusAt].sort((a, b) => a - b);
    },
    [focusAt],
  );
  const getItemKey = useCallback((index: number) => rowKeys[index], [rowKeys]);
  const { virtualizer, scrollMargin } = usePageVirtualizer({
    count: rows.length,
    estimateSize: () => (phone ? ROW_PX.phone : ROW_PX.desktop),
    overscan: 6,
    listRef,
    getItemKey,
    rangeExtractor,
  });
  // The page may still stand where the view before this list was left. Before `useListPlace`, which knows better when
  // this list was left somewhere itself.
  useLayoutEffect(() => {
    const page = pageScroller();
    if (page) page.scrollTop = 0;
  }, []);
  useListPlace({
    slot: address,
    ready: !refreshing,
    rowKeys,
    virtualizer,
    listRef,
    scroller: pageScroller,
    hasMore,
    loadMore,
  });

  const items = virtualizer.getVirtualItems();
  const inView = virtualizer.range;
  const stopAt = focusAt >= 0 ? focusAt : (inView?.startIndex ?? 0);
  const nearEnd = inView !== null && rows.length - 1 - inView.endIndex <= NEAR_END_ROWS;
  useEffect(() => {
    if (nearEnd && hasMore) loadMore();
  }, [nearEnd, hasMore, loadMore]);

  // An arrow may lead to a row that is not in the page yet: it is drawn first, because it has the focus, and takes the
  // keyboard then.
  const goTo = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (goTo.current === null || goTo.current !== focusKey) return;
    goTo.current = null;
    listRef.current?.querySelector<HTMLElement>(`[data-index="${focusAt}"] .kb-memrow__title`)?.focus();
  }, [focusKey, focusAt]);
  const onFocus = (e: FocusEvent<HTMLElement>) => {
    const key = (e.target as HTMLElement).closest<HTMLElement>("[data-row-key]")?.dataset.rowKey;
    if (key) setFocusKey(key);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const target = e.target as HTMLElement;
    if (!target.classList.contains("kb-memrow__title")) return;
    const at = rowKeys.indexOf(target.closest<HTMLElement>("[data-row-key]")?.dataset.rowKey ?? "");
    const next = rovingIndex(e.key, at, rows.length);
    if (next === null) return;
    e.preventDefault();
    goTo.current = rowKeys[next];
    setFocusKey(rowKeys[next]);
  };

  return (
    <div
      ref={listRef}
      className="kb-memlist"
      role="list"
      aria-label="memories"
      aria-busy={refreshing}
      style={{ height: virtualizer.getTotalSize() }}
      onFocus={onFocus}
      onKeyDown={onKeyDown}
    >
      {items.map((item) => (
        // Placed with `top`, not a transform: that would put a row's open menu under the rows after it.
        <div
          key={rowKeys[item.index]}
          ref={virtualizer.measureElement}
          className="kb-memlist__vrow"
          data-index={item.index}
          role="listitem"
          aria-posinset={item.index + 1}
          aria-setsize={hasMore ? -1 : rows.length}
          style={{ top: item.start - scrollMargin }}
        >
          {drawRow(rows[item.index], rowKeys[item.index], item.index === stopAt)}
        </div>
      ))}
    </div>
  );
}
