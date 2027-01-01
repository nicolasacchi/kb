// The width of the left column of terminals: its three sizes, how far its edge goes, and what a row shows at which
// width. Pure: no DOM, no React, no storage. All widths are px of the column.
//
// A row shows more as the column grows, one thing at a time and always in the same place, so a drag moves nothing:
//   1  icon, number, mark of its state, one short word
//   2  the name in place of the word
//   3  for how long, or "needs you"
//   4  the project
//   5  the state as a word
//   6  what it is doing, its program, its context, and everything else the list has
// Details go away a little below the width where they come (`LEVEL_BACK_PX`), so nothing flickers at the limit.

export const COL_SMALL = 84;
export const COL_MEDIUM = 176;
export const COL_LARGE = 252;
export const COL_MIN = COL_SMALL;
/** The most it can be, in a window wide enough for it (`maxColumn`). */
export const COL_MAX = 420;
/** The three sizes, small to large. */
export const REST: readonly number[] = [COL_SMALL, COL_MEDIUM, COL_LARGE];
const SIZE_NAMES: readonly string[] = ["small", "medium", "large"];

/** `LEVEL_UP[n - 1]`: the width where step n comes. */
export const LEVEL_UP: readonly number[] = [84, 112, 140, 168, 212, 236];
export const LEVEL_BACK_PX = 8;
/** The step with everything. */
export const FULL_LEVEL = LEVEL_UP.length;
/** A drag this near to one of the three sizes takes it. */
export const SNAP_PX = 8;
/** One press of an arrow key. */
export const KEY_STEP_PX = 8;

/** The widest the column can be in a window this wide. */
export const maxColumn = (windowWidth: number): number => Math.max(COL_MIN, Math.min(COL_MAX, Math.floor(windowWidth * 0.4)));

export const clampColumn = (px: number, max: number = COL_MAX): number => Math.round(Math.min(max, Math.max(COL_MIN, px)));

/** The step shown at `px` when the last one was `was`. */
export function levelAt(px: number, was = 1): number {
  let n = Math.min(FULL_LEVEL, Math.max(1, was));
  while (n < FULL_LEVEL && px >= LEVEL_UP[n]) n += 1;
  while (n > 1 && px < LEVEL_UP[n - 1] - LEVEL_BACK_PX) n -= 1;
  return n;
}

/** Where a dragged edge stands: on one of the three sizes when it is near it. */
export const snapColumn = (px: number): number => REST.find((r) => Math.abs(r - px) <= SNAP_PX) ?? px;

/** The size the button, the key and a double click go to: the next larger one, and from the largest the smallest. */
export const nextRest = (px: number, max: number = COL_MAX): number => REST.find((r) => r > px && r <= max) ?? COL_SMALL;

/** "small", "medium", "large", or "" between them. */
export const sizeName = (px: number): string => SIZE_NAMES[REST.indexOf(px)] ?? "";

/** For someone who hears the width: "176 px, medium". */
export const columnText = (px: number): string => [`${px} px`, sizeName(px)].filter((s) => s !== "").join(", ");
