// HUBSWITCH — the words and the focus stepping the switcher column shares
// between its two modes (the open list and the mini rail). Pure: no React, no
// DOM, no clock; the run states are the rows' own.

import { RUN_LABEL, RUN_STATES, countRuns, type RunState } from "./runState";

/** "2 working · 1 idle": only the states that have terminals, in attention order; "" for none. */
export function runSummary(runs: readonly RunState[]): string {
  const counts = countRuns(runs);
  return RUN_STATES.filter((s) => counts[s] > 0)
    .map((s) => `${counts[s]} ${RUN_LABEL[s]}`)
    .join(" · ");
}

/** A rail mark's accessible name: "<title>, <run word>, <project>" plus its attention marks in words. */
export function railMarkName(m: {
  title: string;
  run: RunState;
  project: string;
  asks: boolean;
  finished: boolean;
  /** One of two terminals on the page, and not the active one (that one is the current page). */
  onPage?: boolean;
}): string {
  return `${m.title}, ${RUN_LABEL[m.run]}, ${m.project}${m.asks ? ", asks for you" : ""}${m.finished ? ", finished" : ""}${m.onPage ? ", on this page" : ""}`;
}

/**
 * Where a roving key moves focus from item `index` of `count`, or null when the key is not a roving key
 * or there is nowhere to go (the ends do not wrap).
 */
export function rovingIndex(key: string, index: number, count: number): number | null {
  if (index < 0 || index >= count) return null;
  let next: number;
  switch (key) {
    case "ArrowDown":
      next = index + 1;
      break;
    case "ArrowUp":
      next = index - 1;
      break;
    case "Home":
      next = 0;
      break;
    case "End":
      next = count - 1;
      break;
    default:
      return null;
  }
  return next < 0 || next >= count || next === index ? null : next;
}

/** The one tab stop of a roving list: the item that has focus, else the open terminal, else the first. */
export function rovingStop(ids: readonly string[], focusId: string | null, currentId: string | null): string | null {
  if (focusId !== null && ids.includes(focusId)) return focusId;
  if (currentId !== null && ids.includes(currentId)) return currentId;
  return ids[0] ?? null;
}

/** Height in px of the fade the rail draws on an edge that has more marks beyond it (hubSwitcher.css draws the same). */
export const RAIL_FADE_PX = 24;

/** Which edges of a vertical scroller have content beyond them (a sub-pixel remainder is not "more"). */
export function scrollEdges(scrollTop: number, clientHeight: number, scrollHeight: number): { top: boolean; bottom: boolean } {
  return { top: scrollTop > 1, bottom: scrollHeight - clientHeight - scrollTop > 1 };
}

/**
 * How far to scroll a view so an item sits inside it, `margin` clear of both edges: 0 when it already does,
 * else the smallest move (negative is up). Coordinates are any one shared axis, such as client rect tops.
 */
export function nearestScrollDelta(
  viewTop: number,
  viewBottom: number,
  itemTop: number,
  itemBottom: number,
  margin: number,
): number {
  if (itemTop < viewTop + margin) return itemTop - (viewTop + margin);
  if (itemBottom > viewBottom - margin) return itemBottom - (viewBottom - margin);
  return 0;
}

/** A press that will open the link in THIS tab: the primary button with no new-tab or new-window modifier. */
export function opensHere(e: { button: number; metaKey: boolean; ctrlKey: boolean; shiftKey: boolean }): boolean {
  return !(e.button > 0) && !e.metaKey && !e.ctrlKey && !e.shiftKey;
}
