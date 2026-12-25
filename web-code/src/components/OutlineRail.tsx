import { useEffect, useMemo, useRef, useState } from "react";
import { rovingIndex } from "@kb/ui/rowKeys";
import type { Symbol } from "../api/types";
import { buildOutline, flattenOutline, outlineKinds, symbolAtLine } from "../lib/outline";
import { highlightSegments, speedFilterItems } from "../lib/speedSearch";

export interface OutlineRailProps {
  symbols: Symbol[];
  /// 1-based caret line. The symbol around it is marked and kept in view.
  currentLine?: number | null;
  onJump: (line: number) => void;
}

/// Right rail — the current file's symbol outline (functions/methods/
/// classes for the seven "tags" languages, or the hierarchical dotted
/// key-path outline for YAML/TOML/JSON — both ride the same `Symbol` shape,
/// see `api/types.ts`'s doc). Click → scroll `CodeView` to that symbol's
/// start line.
///
/// Where you are: the row of the symbol around the caret carries
/// `aria-current`, a bar and heavier type, and the list scrolls to it on its
/// own (never while the keyboard is inside the list, and never the page).
///
/// The whole list is ONE tab stop: Tab lands on the current symbol, j/k, the
/// arrows, Home and End move inside, Enter jumps.
///
/// V3.N1 — speed search: when the list has focus, typing opens an inline
/// filter box (substring-first / subsequence fallback via
/// `lib/speedSearch.ts`); Esc clears; Enter jumps the first/selected match.
export default function OutlineRail({ symbols, currentLine = null, onJump }: OutlineRailProps) {
  const flat = useMemo(() => flattenOutline(buildOutline(symbols)), [symbols]);
  const kinds = useMemo(() => outlineKinds(symbols), [symbols]);
  const current = useMemo(
    () => (currentLine === null ? null : symbolAtLine(symbols, currentLine)),
    [symbols, currentLine],
  );
  const [filter, setFilter] = useState("");
  const [filterOpen, setFilterOpen] = useState(false);
  /// The row the keyboard walked to; null while nobody walks, when the tab
  /// stop is the current symbol.
  const [cursor, setCursor] = useState<number | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const listRef = useRef<HTMLUListElement | null>(null);

  const hits = useMemo(
    () => speedFilterItems(flat, filter, (r) => r.symbol.name),
    [flat, filter],
  );
  const currentIndex = current ? hits.findIndex((h) => h.item.symbol === current) : -1;
  const stop = Math.max(0, Math.min(cursor ?? currentIndex, hits.length - 1));

  useEffect(() => {
    // Reset filter when the symbol set swaps (file change).
    setFilter("");
    setFilterOpen(false);
    setCursor(null);
  }, [symbols]);

  // Keep the current symbol in the list's own window. Only the list scrolls:
  // the operator may be reading another section of the rail.
  useEffect(() => {
    const list = listRef.current;
    if (!list || currentIndex < 0 || list.contains(document.activeElement)) return;
    const row = list.querySelector<HTMLElement>('[aria-current="location"]');
    if (!row) return;
    const box = list.getBoundingClientRect();
    const at = row.getBoundingClientRect();
    if (at.top < box.top) list.scrollTop -= box.top - at.top + at.height;
    else if (at.bottom > box.bottom) list.scrollTop += at.bottom - box.bottom + at.height;
  }, [currentIndex, symbols]);

  function focusRow(i: number) {
    listRef.current?.querySelector<HTMLElement>(`[data-kbc-outline-row="${i}"]`)?.focus();
  }

  function walkTo(i: number) {
    setCursor(i);
    focusRow(i);
  }

  function openFilter(seed: string) {
    setFilterOpen(true);
    setFilter(seed);
    setCursor(0);
    requestAnimationFrame(() => inputRef.current?.focus());
  }

  function clearFilter() {
    setFilter("");
    setFilterOpen(false);
    setCursor(null);
    requestAnimationFrame(() => rootRef.current?.querySelector<HTMLElement>('[tabindex="0"]')?.focus());
  }

  function onRootKeyDown(e: React.KeyboardEvent) {
    // When the filter input is focused its own handler owns the keys.
    if (e.target instanceof HTMLInputElement) return;
    if (e.metaKey || e.ctrlKey || e.altKey) return;

    if (e.key === "Escape" && filterOpen) {
      e.preventDefault();
      clearFilter();
      return;
    }
    const step = e.key === "j" ? "ArrowDown" : e.key === "k" ? "ArrowUp" : e.key;
    if (step === "ArrowDown" || step === "ArrowUp" || step === "Home" || step === "End") {
      e.preventDefault();
      const next = rovingIndex(step, stop, hits.length);
      if (next !== null) walkTo(next);
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      const hit = hits[stop];
      if (hit) onJump(hit.item.symbol.line_start);
      return;
    }
    if (e.key === "/" || e.key === "f") {
      e.preventDefault();
      openFilter("");
      return;
    }
    // Type-ahead: a single printable char opens the speed-search box. Space is
    // the button's own key and the app's leader.
    if (e.key.length === 1 && e.key !== " ") {
      e.preventDefault();
      openFilter(e.key);
    }
  }

  if (symbols.length === 0) {
    return <div className="kbc-outline kbc-outline--empty">No symbols in this file</div>;
  }

  return (
    <div
      ref={rootRef}
      className="kbc-outline-wrap"
      onKeyDown={onRootKeyDown}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) setCursor(null);
      }}
      data-kbc-outline
    >
      {filterOpen && (
        <input
          ref={inputRef}
          className="kbc-outline__filter"
          type="text"
          value={filter}
          placeholder="Filter symbols…"
          aria-label="Filter symbols"
          onChange={(e) => {
            setFilter(e.target.value);
            setCursor(0);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              clearFilter();
              return;
            }
            if (e.key === "Enter") {
              e.preventDefault();
              const hit = hits[stop];
              if (hit) onJump(hit.item.symbol.line_start);
              return;
            }
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              setCursor(rovingIndex(e.key, stop, hits.length) ?? stop);
            }
          }}
        />
      )}
      <ul className="kbc-outline" ref={listRef}>
        {hits.map(({ item, ranges }, i) => {
          const { symbol, depth } = item;
          const walked = cursor !== null && i === stop;
          const here = i === currentIndex;
          const kind = kinds.get(symbol.kind) ?? null;
          return (
            <li key={`${symbol.ordinal}`} style={{ paddingLeft: `${depth * 12}px` }}>
              <button
                type="button"
                className={
                  "kbc-outline__item" +
                  (walked ? " kbc-outline__item--focused" : "") +
                  (here ? " kbc-outline__item--current" : "")
                }
                aria-current={here ? "location" : undefined}
                tabIndex={i === stop ? 0 : -1}
                data-kbc-outline-row={i}
                onClick={() => onJump(symbol.line_start)}
                title={[symbol.name, symbol.container, `${symbol.kind}, line ${symbol.line_start}`]
                  .filter(Boolean)
                  .join(" · ")}
              >
                <span className="kbc-outline__name">
                  {ranges.length === 0
                    ? symbol.name
                    : highlightSegments(symbol.name, ranges).map((seg, si) =>
                        seg.hit ? (
                          <mark key={si} className="kbc-speedsearch__mark">
                            {seg.text}
                          </mark>
                        ) : (
                          <span key={si}>{seg.text}</span>
                        ),
                      )}
                </span>
                {kind && <span className="kbc-outline__kind">{kind}</span>}
              </button>
            </li>
          );
        })}
        {hits.length === 0 && (
          <li className="kbc-outline--empty" style={{ listStyle: "none" }}>
            No matches
          </li>
        )}
      </ul>
    </div>
  );
}
