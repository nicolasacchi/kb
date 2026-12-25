import { docKey } from "../lib/dedupeDocs";
import {
  type CSSProperties,
  forwardRef,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useIsMobile } from "../hooks/useIsMobile";
import { usePageVirtualizer } from "../hooks/usePageVirtualizer";
import { followCursor, tabStopIndex } from "../lib/cursorFocus";
import Card from "./Card";
import type { DocSummary } from "../api/client";
import type { Progress } from "../hooks/useReadingProgress";
import type { SessionRow } from "../api/sessions";

// S-milestone S5 — virtualised card grid for the gallery's
// scale-mode path. It scrolls with the page (hooks/usePageVirtualizer.ts), so
// there is no second scroll bar inside the Library.
//
// Computes columns from the parent width to match the legacy
// `repeat(auto-fill, minmax(280px, 1fr))` grid behaviour. `onEnd` is
// called once when the viewport reaches the last ~3 rows; the caller
// (useDocs.loadMore) must be idempotent while a fetch is in flight.
//
// W2.6a — the roving cursor (`hooks/useRovingCursor.ts`, driven from
// `routes/gallery.tsx`) needs (a) the live `cols` count for its grid h/l
// column math, exposed via `onColsChange` rather than lifting `cols` state
// up wholesale (`cols` is otherwise this component's own concern), and (b)
// an imperative `scrollToIndex` so the virtualizer follows the cursor —
// FileTree.tsx's `scrollToIndex(focusedIndex, {align:"auto"})` precedent.
// The focused card gets its outline via a thin wrapper div
// (`.kb-card--focused`). The keyboard focus follows the cursor only when it is
// already inside the grid (`followCursor`), so moving the cursor never takes the
// focus away from something else.

export interface VirtualGridHandle {
  scrollToIndex: (index: number) => void;
}

type Props = {
  docs: DocSummary[];
  kb: string;
  progress: Map<string, Progress>;
  /// Sessions-gallery join — artifact_id → SessionRow (session-shaped cards).
  sessions?: Map<string, SessionRow>;
  onEnd?: () => void;
  hasMore?: boolean;
  /// W2.6a — the flat doc index the roving cursor currently focuses (-1 or
  /// undefined = none). The corresponding card's wrapper gets
  /// `.kb-card--focused`.
  focusedIndex?: number;
  /// Fires whenever the computed column count changes, so the caller's
  /// `useRovingCursor({cols})` stays in sync with this component's own
  /// ResizeObserver-derived layout.
  onColsChange?: (cols: number) => void;
};

// OL L4 — calmer, wider cards: a 280px min-width gives
// floor((W + 14) / (280 + 14)) columns for a content width W (e.g. 4 once W
// reaches 1162px) and steps down as the viewport narrows.
const CARD_MIN_WIDTH = 280;
const ROW_GAP = 14;
// Rows are positioned at a FIXED `index * ESTIMATED_ROW_HEIGHT` stride and
// never measured, so this must equal the real per-row height or rows
// overlap/gap. `.kb-card` is a fixed 196px (chrome.css) + this 14px
// ROW_GAP = 210 — keep the two coupled. (A card taller than the stride is
// what caused the gallery overflow; the fixed card height + content clamps
// guarantee it can't happen.)
const ESTIMATED_ROW_HEIGHT = 210;
/// PHUI2 LIB — the phone's compact card. ONE pair, coupled like the desktop 196 + 14: the card height is handed to
/// CSS as an inline `--kb-card-h` on the grid (phone only; `phone/library.css` reads it for `.kb-card`), and the
/// stride the virtualizer uses is that height plus the row gap, so the two can never disagree.
export const PHONE_CARD_H = 132;
export const GRID_ROW_GAP = ROW_GAP;
export const PHONE_ROW_STRIDE = PHONE_CARD_H + ROW_GAP;
export const DESKTOP_ROW_STRIDE = ESTIMATED_ROW_HEIGHT;

const VirtualGrid = forwardRef<VirtualGridHandle, Props>(function VirtualGrid(
  { docs, kb, progress, sessions, onEnd, hasMore, focusedIndex, onColsChange },
  handleRef,
) {
  const parentRef = useRef<HTMLDivElement>(null);
  const isMobile = useIsMobile();
  const [cols, setCols] = useState(1);

  // Before the first paint: the grid must not show one wide column and then its real ones.
  useLayoutEffect(() => {
    const el = parentRef.current;
    if (!el) return;
    const update = () =>
      setCols(Math.max(1, Math.floor((el.clientWidth + ROW_GAP) / (CARD_MIN_WIDTH + ROW_GAP))));
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    onColsChange?.(cols);
  }, [cols, onColsChange]);

  const rowCount = useMemo(() => Math.ceil(docs.length / cols), [docs.length, cols]);

  const { virtualizer: rowVirtualizer, scrollMargin } = usePageVirtualizer({
    count: rowCount,
    estimateSize: () => (isMobile ? PHONE_ROW_STRIDE : ESTIMATED_ROW_HEIGHT),
    overscan: 4,
    listRef: parentRef,
  });

  // The stride is read through `estimateSize`, but tanstack's measurement memo does not depend on that closure:
  // crossing the phone breakpoint while mounted (rotation, a window resize) must drop the cached offsets itself.
  useEffect(() => {
    rowVirtualizer.measure();
  }, [isMobile, rowVirtualizer]);

  useImperativeHandle(
    handleRef,
    () => ({
      scrollToIndex: (index: number) => {
        rowVirtualizer.scrollToIndex(Math.floor(index / cols), { align: "auto" });
      },
    }),
    [rowVirtualizer, cols],
  );

  const items = rowVirtualizer.getVirtualItems();
  const lastIndex = items.length > 0 ? items[items.length - 1].index : -1;
  useEffect(() => {
    if (hasMore && onEnd && lastIndex >= rowCount - 3) {
      onEnd();
    }
  }, [hasMore, onEnd, lastIndex, rowCount]);

  // The cards are one tab stop: the cursor's card, else the first one in sight.
  const firstDrawn = items.length > 0 ? items[0].index * cols : 0;
  const lastDrawn = Math.min(docs.length, (lastIndex + 1) * cols) - 1;
  const firstInSight = (rowVirtualizer.range?.startIndex ?? 0) * cols;
  const stop = tabStopIndex(focusedIndex ?? -1, firstInSight, firstDrawn, lastDrawn);

  useEffect(() => {
    followCursor(parentRef.current);
  }, [focusedIndex]);

  return (
    <div
      ref={parentRef}
      className="virtual-grid"
      role="list"
      aria-label={`${docs.length} artifacts in ${kb}`}
      style={
        {
          position: "relative",
          // The page is a flex column: squeezed to what fits, the scroll bar would end at the drawn rows.
          flexShrink: 0,
          height: rowVirtualizer.getTotalSize(),
          width: "100%",
          ...(isMobile ? { "--kb-card-h": `${PHONE_CARD_H}px` } : {}),
        } as CSSProperties
      }
    >
      {items.map((row) => {
        const start = row.index * cols;
        const slice = docs.slice(start, start + cols);
        return (
          <div
            key={row.index}
            data-row={row.index}
            role="presentation"
            style={{
              position: "absolute",
              top: 0,
              left: 0,
              width: "100%",
              transform: `translateY(${row.start - scrollMargin}px)`,
              display: "grid",
              gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))`,
              gap: `${ROW_GAP}px`,
              paddingBottom: `${ROW_GAP}px`,
            }}
          >
            {slice.map((d, i) => {
              const flatIndex = start + i;
              const isFocused = focusedIndex === flatIndex;
              return (
                <div
                  key={docKey(kb, d.id)}
                  className={isFocused ? "kb-card--focused" : undefined}
                  role="listitem"
                  aria-posinset={flatIndex + 1}
                  aria-setsize={hasMore ? -1 : docs.length}
                  data-kb-index={flatIndex}
                  data-kb-cursor={isFocused ? "true" : undefined}
                >
                  <Card
                    doc={d}
                    kb={kb}
                    progress={progress.get(d.id)}
                    session={sessions?.get(d.id)}
                    tabStop={flatIndex === stop}
                  />
                </div>
              );
            })}
          </div>
        );
      })}
    </div>
  );
});

export default VirtualGrid;
