// What the operator last chose for the two side panels of a terminal's page, as this browser keeps it.
// Only a click writes these keys. What is SHOWN may differ in a narrow window (`paneRoom.ts`), and that is
// never stored. Reads and writes never throw: without storage a choice just does not persist.

import { SWITCH_OPEN_KEY } from "./hub/switchModel";
import type { Side, SideMode } from "./paneRoom";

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

/** The left column: a stored "1" is the open list; "0", nothing stored or no storage is the mini rail. */
export function readList(): boolean {
  return read(SWITCH_OPEN_KEY) === "1";
}

/** Both choices as modes. */
export function readChosen(): Record<Side, SideMode> {
  const rail = readRail();
  return { left: readList() ? "open" : "mini", right: !rail.open ? "closed" : rail.mini ? "mini" : "open" };
}
