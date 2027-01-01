// What the operator last chose for the two side panels of a terminal's page, as this browser keeps it.
// Only the operator's own act writes these keys. What is SHOWN may differ in a narrow window (`paneRoom.ts`), and that is
// never stored. Reads and writes never throw: without storage a choice just does not persist.

import { COL_LARGE, COL_SMALL, FULL_LEVEL, LEVEL_UP, clampColumn } from "./hub/columnLevels";
import { SWITCH_OPEN_KEY } from "./hub/switchModel";
import type { Chosen } from "./paneRoom";

/** The width of the left column in px, a whole number. */
export const COLUMN_KEY = "kb-term-column-px";

/** `"0"`: the right panel is closed. Anything else, or nothing: it is visible. */
export const RAIL_OPEN_KEY = "kb-term-rail-open";
/** `"1"`: the right panel's visible mode is the mini strip (kept while it is closed). */
export const RAIL_MINI_KEY = "kb-term-rail-mini";

function read(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

export function writeChoice(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // storage unavailable: the choice just does not persist
  }
}

/** The right panel: whether it is visible, and whether its visible mode is the mini strip. */
export function readRail(): { open: boolean; mini: boolean } {
  return { open: read(RAIL_OPEN_KEY) !== "0", mini: read(RAIL_MINI_KEY) === "1" };
}

/**
 * The left column's width. A browser that has none yet had a list that was open or closed (`SWITCH_OPEN_KEY`): an
 * open one is the large column, everything else the small one. So is a stored value that is no number.
 */
export function readColumn(): number {
  const raw = read(COLUMN_KEY);
  if (raw === null) return read(SWITCH_OPEN_KEY) === "1" ? COL_LARGE : COL_SMALL;
  return /^-?\d{1,9}$/.test(raw) ? clampColumn(Number(raw)) : COL_SMALL;
}

/** Keep the width, and what an older kb in this browser would open: its list, for a column that shows everything. */
export function writeColumn(px: number): void {
  writeChoice(COLUMN_KEY, String(px));
  writeChoice(SWITCH_OPEN_KEY, px >= LEVEL_UP[FULL_LEVEL - 1] ? "1" : "0");
}

/** Both sides as chosen. */
export function readChosen(): Chosen {
  const rail = readRail();
  return { left: readColumn(), right: !rail.open ? "closed" : rail.mini ? "mini" : "open" };
}
