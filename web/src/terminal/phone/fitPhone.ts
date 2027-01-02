// T18 — "Fit to phone": the grid size that fills the visible Watch area.
//
// The pty is resized by the explicit action that calls this, and by the kept fit
// below; watching, the composer and the soft keyboard never do.
//
// The grid is planned from the cell xterm renders at the phone's own font
// (`referenceCell`), with the arithmetic "Fit to window" uses (`cellsThatFit`):
// xterm sizes the whole screen in device pixels and rounds it once, so a cell
// read back as the screen's box over its grid is off by up to half a CSS pixel
// over that grid. Dividing the view by it asked for 46 rows of a 412 x 806 view
// at font 13 and scale 2.625 where 47 fit, and can ask for one column more than
// fits when the grid on screen is much narrower than the one planned.

import { GRID_BOUNDS, cellSpan, cellsThatFit, type DeviceCell } from "../fitWindow";
import { KB_MIN_DELTA_PX } from "./keyboardOpen";
import { FONT_STEPS } from "./scrollerCore";

export interface PhoneMeasure {
  /** Width of the horizontally pannable wrapper (what the eye sees), in CSS px. */
  visibleWidth: number;
  /** Height the Watch area is allocated (above the Drive dock), in CSS px. */
  visibleHeight: number;
  /** One rendered cell at the phone's font, in device px, with the scale factor it was taken at. */
  cell: DeviceCell & { dpr: number };
}

/** The most columns and rows whose rendered screen is inside the view; null if unmeasurable or not even one cell fits. */
export function fitDims(m: PhoneMeasure | null): { cols: number; rows: number } | null {
  if (m === null) return null;
  const cols = cellsThatFit(m.visibleWidth, m.cell.w, m.cell.dpr);
  const rows = cellsThatFit(m.visibleHeight, m.cell.h, m.cell.dpr);
  if (cols < 1 || rows < 1) return null;
  return { cols, rows };
}

// THE KEPT FIT. A fit is right when it is made, and then the grid, the text size or the width of the view changes.
// So an accepted "Fit to phone" is remembered (`fitKept.ts`) and ONE rule holds after every such change: every
// column is inside the view. Two hands keep it, and both only when one of those changed, never per write:
//   * the text is drawn no larger than the width allows (`wholeFont`; `PhoneTerminal.tsx`), at once and only here;
//   * the grid is taken again at the chosen text size (`keptTake`; `useKeptFit.ts`), once, and only while the web
//     owns it from here or nobody does.

/** The text is never made smaller than this to show a whole row (a chosen 8 stays 8). */
export const WHOLE_MIN_FONT = 9;

/**
 * The size to draw the text at: `wanted`, or the largest step below it at which the whole grid is as wide as the
 * view. `wanted` too when no step does it (the view pans then) and while that cannot be told (`fits` is null).
 */
export function wholeFont(wanted: number, fits: (px: number) => boolean | null): number {
  if (fits(wanted) !== false) return wanted;
  for (let i = FONT_STEPS.length - 1; i >= 0; i -= 1) {
    const px = FONT_STEPS[i];
    if (px < wanted && px >= WHOLE_MIN_FONT && fits(px) === true) return px;
  }
  return wanted;
}

/**
 * The grid a kept fit asks for, or null when the one on screen may stay: no column of it is cut, and (when the
 * reader chose another text size) it fills the width. A grid that is merely narrower is left alone. One that leaves
 * as much height empty as a keyboard takes is not: it was fitted while the keyboard was up, and now it is down (`grow`).
 * The soft keyboard never counts: a view much shorter than at the last fit has one over it, whether or not the
 * page can tell yet (back from another app it slides away while nothing has the focus), and the rows are then
 * those of the height at that fit (`height`; 0 when it was made at another width).
 */
export function keptTake(
  m: PhoneMeasure | null,
  grid: { cols: number; rows: number },
  o: { resized: boolean; height: number; grow?: boolean },
): { cols: number; rows: number } | null {
  const covered = m !== null && o.height - m.visibleHeight >= KB_MIN_DELTA_PX;
  const dims = fitDims(covered ? { ...m, visibleHeight: o.height } : m);
  if (m === null || dims === null) return null;
  const cut = dims.cols < grid.cols;
  const wider = dims.cols > grid.cols && o.resized;
  const halfEmpty = o.grow !== false && m.visibleHeight - cellSpan(grid.rows, m.cell.h, m.cell.dpr) >= KB_MIN_DELTA_PX;
  if (!cut && !wider && !halfEmpty) return null;
  // The daemon refuses a smaller one: the text is as large as it gets here.
  return dims.cols < GRID_BOUNDS.minCols || dims.rows < GRID_BOUNDS.minRows ? null : dims;
}
