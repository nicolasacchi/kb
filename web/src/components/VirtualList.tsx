import { docKey } from "../lib/dedupeDocs";
import {
  forwardRef,
  type CSSProperties,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from "react";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { Icon } from "@kb/ui/icons";
import ListRow from "./ListRow";
import type { DocSummary } from "../api/client";
import { useUrl } from "../hooks/useUrl";
import { useIsMobile } from "../hooks/useIsMobile";
import { usePageVirtualizer } from "../hooks/usePageVirtualizer";
import { followCursor, tabStopIndex } from "../lib/cursorFocus";
import { useCodeRefCounts } from "../hooks/useCodeRefs";
import { galleryRefCount } from "../lib/codeRefCounts";
import { parseSortParams } from "../lib/sort";
import {
  LIST_COLUMNS,
  ariaSort,
  columnsStorageKey,
  gridTemplate,
  nextSort,
  parseColumns,
  serializeColumns,
  toggleColumn,
  type ListColumnId,
} from "../lib/listColumns";

// S-milestone S5 — virtualised list rendering. Mirrors VirtualGrid: it scrolls
// with the page (hooks/usePageVirtualizer.ts).
//
// W2.6a — same roving-cursor plumbing as VirtualGrid (`focusedIndex` +
// imperative `scrollToIndex`), minus the column math (a list is always 1
// col). The focused row's class rides the EXISTING per-row positioning
// `<div>` — no extra wrapper needed here.
export interface VirtualListHandle {
  scrollToIndex: (index: number) => void;
}

type Props = {
  docs: DocSummary[];
  kb: string;
  onEnd?: () => void;
  hasMore?: boolean;
  /// W2.6a — the flat doc index the roving cursor currently focuses.
  focusedIndex?: number;
};

const ESTIMATED_ROW_HEIGHT = 32;
/// PHUI2 LIB (probe Q3) — the phone Index row is two lines (title, then folder and age), painted 61 px tall by
/// `mobile.css`, so the desktop 32 px stride made consecutive rows overlap. On a phone the rows are MEASURED
/// (`measureElement`) and this is only the first-paint estimate.
export const PHONE_LIST_ROW_ESTIMATE = 61;

const VirtualList = forwardRef<VirtualListHandle, Props>(function VirtualList(
  { docs, kb, onEnd, hasMore, focusedIndex },
  handleRef,
) {
  const parentRef = useRef<HTMLDivElement>(null);
  const isMobile = useIsMobile();
  const { params, setMany } = useUrl();
  const { sort, dir } = parseSortParams(params);
  const [columns, setColumns] = useState<ListColumnId[]>(() =>
    parseColumns(readStored(kb)),
  );
  // The choice is per kb: reload it when the corpus changes.
  const [columnsKb, setColumnsKb] = useState(kb);
  if (columnsKb !== kb) {
    setColumnsKb(kb);
    setColumns(parseColumns(readStored(kb)));
  }
  const applyColumns = (next: ListColumnId[]) => {
    setColumns(next);
    try {
      localStorage.setItem(columnsStorageKey(kb), serializeColumns(next));
    } catch {
      // storage denied/full: the choice holds for this session only.
    }
  };
  // The shared coderef feed walk only runs while the Refs column is visible.
  const showRefs = columns.includes("refs");
  const refCounts = useCodeRefCounts(showRefs ? kb : null);

  const { virtualizer: rowVirtualizer, scrollMargin } = usePageVirtualizer({
    count: docs.length,
    estimateSize: () => (isMobile ? PHONE_LIST_ROW_ESTIMATE : ESTIMATED_ROW_HEIGHT),
    overscan: 12,
    listRef: parentRef,
  });

  useImperativeHandle(
    handleRef,
    () => ({
      scrollToIndex: (index: number) => {
        rowVirtualizer.scrollToIndex(index, { align: "auto" });
      },
    }),
    [rowVirtualizer],
  );

  const items = rowVirtualizer.getVirtualItems();
  const lastIndex = items.length > 0 ? items[items.length - 1].index : -1;
  useEffect(() => {
    if (hasMore && onEnd && lastIndex >= docs.length - 12) {
      onEnd();
    }
  }, [hasMore, onEnd, lastIndex, docs.length]);

  // The rows are one tab stop: the cursor's row, else the first one in sight.
  const firstDrawn = items.length > 0 ? items[0].index : 0;
  const stop = tabStopIndex(focusedIndex ?? -1, rowVirtualizer.range?.startIndex ?? 0, firstDrawn, lastIndex);

  useEffect(() => {
    followCursor(parentRef.current);
  }, [focusedIndex]);

  const columnItems: MenuItem[] = LIST_COLUMNS.map((col) => {
    const on = columns.includes(col.id);
    return {
      id: col.id,
      label: col.label,
      icon: <span className="list-head__tick">{on ? <Icon.Check /> : null}</span>,
      disabled: col.locked,
      attrs: {
        role: "menuitemcheckbox",
        "aria-checked": String(on),
        "data-testid": `index-col-${col.id}`,
      },
      onSelect: () => applyColumns(toggleColumn(columns, col.id)),
    };
  });

  return (
    <div
      className="virtual-list list"
      style={{ "--list-cols": gridTemplate(columns), flexShrink: 0 } as CSSProperties}
    >
      {/* The headings are a table of their own (they carry aria-sort); the rows under them are a list of links. */}
      <div className="list-head" role="table" aria-label="columns and sort order">
      <div className="list-row list-row--head" role="row" data-testid="index-head">
        {LIST_COLUMNS.filter((c) => columns.includes(c.id)).map((c) => {
          const next = nextSort(c, sort, dir);
          const label = next ? (
            <button
              type="button"
              className="list-head__sort"
              data-testid={`index-sort-${c.id}`}
              onClick={() => setMany({ sort: next.sort, dir: next.dir })}
            >
              {c.label}
              {c.sort === sort && (
                <span className="list-head__dir" aria-hidden="true">
                  {dir === "asc" ? <Icon.ArrowUp /> : <Icon.ArrowDown />}
                </span>
              )}
            </button>
          ) : (
            <span className="list-head__label">{c.label}</span>
          );
          return (
            <div
              key={c.id}
              className={`list-head__cell list-head__cell--${c.align}`}
              data-col={c.id}
              role="columnheader"
              aria-sort={ariaSort(c, sort, dir)}
            >
              {label}
              {c.id === "title" && (
                <div className="list-head__chooser">
                  {/* The column choice is the shared Menu (arrow keys, Esc returns focus to the trigger): one
                      checkbox-role item per column. Menu closes on a pick, so the next column is one more open. */}
                  <Menu
                    fixed
                    align="end"
                    className="list-head__menu"
                    surfaceLabel="Columns"
                    trigger={{ label: "Columns", icon: <Icon.Table />, testId: "index-columns", className: "list-head__columns" }}
                    items={columnItems}
                  />
                </div>
              )}
            </div>
          );
        })}
        <span aria-hidden="true" />
      </div>
      </div>
      <div
        ref={parentRef}
        className="virtual-list__body"
        role="list"
        aria-label={`${docs.length} artifacts in ${kb}`}
        style={{
          position: "relative",
          height: rowVirtualizer.getTotalSize(),
          width: "100%",
        }}
      >
        {items.map((row) => {
          const d = docs[row.index];
          const isFocused = focusedIndex === row.index;
          return (
            <div
              key={docKey(kb, d.id)}
              ref={isMobile ? rowVirtualizer.measureElement : undefined}
              data-index={isMobile ? row.index : undefined}
              className={isFocused ? "list-row--focused" : undefined}
              role="listitem"
              aria-posinset={row.index + 1}
              aria-setsize={hasMore ? -1 : docs.length}
              data-kb-index={row.index}
              data-kb-cursor={isFocused ? "true" : undefined}
              style={{
                position: "absolute",
                top: 0,
                left: 0,
                width: "100%",
                transform: `translateY(${row.start - scrollMargin}px)`,
              }}
            >
              <ListRow
                doc={d}
                kb={kb}
                columns={columns}
                refs={showRefs ? galleryRefCount(refCounts.data, d.id) : 0}
                tabStop={row.index === stop}
              />
            </div>
          );
        })}
      </div>
    </div>
  );
});

function readStored(kb: string): string | null {
  try {
    return localStorage.getItem(columnsStorageKey(kb));
  } catch {
    return null;
  }
}

export default VirtualList;
