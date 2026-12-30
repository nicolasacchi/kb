import { forwardRef, useEffect, useImperativeHandle, useRef } from "react";
import type { DocSummary } from "../../api/client";
import { usePageVirtualizer } from "../../hooks/usePageVirtualizer";
import { followCursor, tabStopIndex } from "../../lib/cursorFocus";
import { docKey } from "../../lib/dedupeDocs";
import { documents } from "../../lib/library";
import DocRow from "./DocRow";

export interface DocListHandle {
  scrollToIndex: (index: number) => void;
}

type Props = {
  docs: DocSummary[];
  kb: string;
  since: number | null;
  nowMs: number;
  rowHeight: number;
  phone: boolean;
  onEnd: () => void;
  hasMore: boolean;
  /** The row the arrow keys are on, -1 for none. */
  focusedIndex: number;
};

// One long list: an open folder, a filter, another order. Only the rows in sight are drawn, and each has one height.
const DocList = forwardRef<DocListHandle, Props>(function DocList(
  { docs, kb, since, nowMs, rowHeight, phone, onEnd, hasMore, focusedIndex },
  handle,
) {
  const list = useRef<HTMLDivElement>(null);
  const { virtualizer, scrollMargin } = usePageVirtualizer({
    count: docs.length,
    estimateSize: () => rowHeight,
    overscan: 12,
    listRef: list,
  });
  useEffect(() => {
    virtualizer.measure();
  }, [virtualizer, rowHeight]);
  useImperativeHandle(
    handle,
    () => ({ scrollToIndex: (index) => virtualizer.scrollToIndex(index, { align: "auto" }) }),
    [virtualizer],
  );

  const items = virtualizer.getVirtualItems();
  const last = items.length > 0 ? items[items.length - 1].index : -1;
  useEffect(() => {
    if (hasMore && last >= docs.length - 12) onEnd();
  }, [hasMore, onEnd, last, docs.length]);

  const stop = tabStopIndex(focusedIndex, virtualizer.range?.startIndex ?? 0, items[0]?.index ?? 0, last);
  useEffect(() => {
    followCursor(list.current);
  }, [focusedIndex]);

  return (
    <div
      ref={list}
      className="kb-lib__list"
      role="list"
      aria-label={`${documents(docs.length)} in ${kb}`}
      style={{ height: virtualizer.getTotalSize() }}
    >
      {items.map((row) => {
        const d = docs[row.index];
        const at = row.index === focusedIndex;
        return (
          <div
            key={docKey(kb, d.id)}
            className="kb-lib__item kb-lib__item--placed"
            role="listitem"
            aria-posinset={row.index + 1}
            aria-setsize={hasMore ? -1 : docs.length}
            data-kb-index={row.index}
            data-kb-cursor={at ? "true" : undefined}
            // `top`, not a transform: a transform would hold the row's menu inside the row.
            style={{ top: row.start - scrollMargin }}
          >
            <DocRow
              doc={d}
              kb={kb}
              since={since}
              nowMs={nowMs}
              height={rowHeight}
              phone={phone}
              tabStop={row.index === stop}
            />
          </div>
        );
      })}
    </div>
  );
});

export default DocList;
