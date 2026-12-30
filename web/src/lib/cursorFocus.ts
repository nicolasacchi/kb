import { pageScroller } from "./pageScroller";

// The keyboard side of a long list (cards, index rows, search results): the list is ONE tab stop, the arrow keys move
// inside it. The cursor itself lives in hooks/useRovingCursor.ts; an item says its place with `data-kb-index`.

/** The list position of the item that holds the keyboard focus, or -1. */
export function focusedItemIndex(): number {
  const at = document.activeElement?.closest<HTMLElement>("[data-kb-index]")?.dataset.kbIndex;
  return at === undefined ? -1 : Number(at);
}

/** The first item at or below the top edge of the page: where a cursor starts, so the page does not jump to its top. */
export function firstItemInSight(): number {
  const edge = pageScroller()?.getBoundingClientRect().top ?? 0;
  for (const el of document.querySelectorAll<HTMLElement>("[data-kb-index]")) {
    if (el.getBoundingClientRect().top >= edge - 1) return Number(el.dataset.kbIndex);
  }
  return 0;
}

/** Which item Tab reaches: the cursor's, else the first in sight. Always one that is drawn, or Tab would skip the list. */
export function tabStopIndex(cursor: number, firstInSight: number, firstDrawn: number, lastDrawn: number): number {
  if (cursor >= firstDrawn && cursor <= lastDrawn) return cursor;
  return Math.min(Math.max(firstInSight, firstDrawn), Math.max(lastDrawn, firstDrawn));
}

/** Bring the keyboard focus along with the cursor, but only when it already is inside `list`. */
export function followCursor(list: HTMLElement | null): void {
  const held = document.activeElement;
  if (!list || !held || !list.contains(held)) return;
  const item = list.querySelector<HTMLElement>('[data-kb-cursor="true"]');
  if (item && !item.contains(held)) item.querySelector<HTMLElement>(".kb-search-card__link, a[href]")?.focus({ preventScroll: true });
}
