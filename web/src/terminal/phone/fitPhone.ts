// T18 — "Fit to phone": the grid size that fills the visible Watch area.
//
// The pty is resized only by the explicit action that calls this; watching,
// the composer and the soft keyboard never do.
//
// The grid is planned from the cell xterm renders at the phone's own font
// (`referenceCell`), with the arithmetic "Fit to window" uses (`cellsThatFit`):
// xterm sizes the whole screen in device pixels and rounds it once, so a cell
// read back as the screen's box over its grid is off by up to half a CSS pixel
// over that grid. Dividing the view by it asked for 46 rows of a 412 x 806 view
// at font 13 and scale 2.625 where 47 fit, and can ask for one column more than
// fits when the grid on screen is much narrower than the one planned.

import { cellsThatFit, type DeviceCell } from "../fitWindow";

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
