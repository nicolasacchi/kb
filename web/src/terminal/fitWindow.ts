// FUTERMFIT — "Fit to window": the grid (cols x rows) that fills the panel's
// host at the terminal's text size (`termFont.ts`). Pure; the caller posts the
// existing `take-size` with the result.
//
// `take-size` comes from an explicit Fit click or a text-size step; from the
// reader entering or leaving full screen in this window (and closing from it);
// once from launching the terminal from this window; and, while the web owns
// the grid or nobody does, from the reader resizing the window, opening,
// closing or shrinking the side panels, and once when a terminal is opened or
// switched to in this window. Focusing a terminal never takes the grid, a
// reconnect does not, and nothing that merely moves the view (a banner, the
// find bar, the status chip) does.
//
// The grid is planned from the cell xterm will really RENDER, not from the
// font's fractional advance. xterm lays the grid out in whole device pixels
// (`renderedCell` mirrors its rounding), so at a 14 px text size a
// 8.4 x 18.48 px glyph box becomes an 8 x 18 px cell at scale factor 1. A grid
// planned from the fractional box is too small by that difference on every
// column and row: 5 columns and 1 row short in a 860 x 600 window, and the font
// fit then cannot give the space back (it can only pick a whole font size).

import { TERM_FONT_DEFAULT } from "./termFont";

/** The daemon's bounds (`take-size` refuses anything outside them). */
export const GRID_BOUNDS = { minCols: 20, maxCols: 500, minRows: 5, maxRows: 200 } as const;

/** xterm's own measurement of one glyph at one font size, in CSS px (its `CharSizeService`). */
export interface CharBox {
  width: number;
  height: number;
}

/** WebGL floors the glyph width to whole device pixels; the DOM renderer keeps the fraction. */
export type CellRenderer = "webgl" | "dom";

export interface CellRounding {
  /** `devicePixelRatio`. */
  dpr: number;
  /** The terminal's `lineHeight` option (default 1). */
  lineHeight?: number;
  /** The terminal's `letterSpacing` option, in px (default 0). */
  letterSpacing?: number;
  renderer?: CellRenderer;
}

/** One rendered cell, in DEVICE px. */
export interface DeviceCell {
  w: number;
  h: number;
}

const ok = (n: number): boolean => Number.isFinite(n) && n > 0;

/**
 * The cell xterm renders for a glyph box, in device px: `_updateDimensions` of
 * its WebGL and DOM renderers (width floored by WebGL only, height ceiled, then
 * the line height floored, the letter spacing rounded). Null for a box or a
 * scale factor that cannot be a cell.
 */
export function renderedCell(char: CharBox, o: CellRounding): DeviceCell | null {
  if (!ok(char.width) || !ok(char.height) || !ok(o.dpr)) return null;
  const charW = o.renderer === "dom" ? char.width * o.dpr : Math.floor(char.width * o.dpr);
  const charH = Math.ceil(char.height * o.dpr);
  const w = charW + Math.round(o.letterSpacing ?? 0);
  const h = Math.floor(charH * (o.lineHeight ?? 1));
  return ok(w) && ok(h) ? { w, h } : null;
}

/** The CSS px `n` cells take on one axis: xterm rounds the whole canvas, not each cell. */
export function cellSpan(n: number, deviceCell: number, dpr: number): number {
  return Math.round((n * deviceCell) / dpr);
}

/** The most cells whose span is at most `px` CSS px (0 when not even one fits). */
export function cellsThatFit(px: number, deviceCell: number, dpr: number): number {
  if (!ok(px) || !ok(deviceCell) || !ok(dpr)) return 0;
  let n = Math.floor((px * dpr) / deviceCell);
  while (cellSpan(n + 1, deviceCell, dpr) <= px) n += 1;
  while (n > 0 && cellSpan(n, deviceCell, dpr) > px) n -= 1;
  return n;
}

export interface WindowMeasure {
  width: number;
  height: number;
  /** The text size the grid is planned at, in px (absent: the default size). */
  font?: number;
  /** One cell per px of font size, from the font alone (`cellProbe.ts`): the estimate used when `cell` is unknown. */
  cellW: number;
  cellH: number;
  /**
   * The cell xterm renders at that text size, in device px, with the scale
   * factor it was taken at: measured from the rendered screen when the terminal
   * is at that size, else predicted (`renderedCell`).
   */
  cell?: DeviceCell & { dpr: number };
}

const clamp = (n: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, n));

/** `null` when the window cannot be measured (zero, negative or non-finite box). */
export function fitWindowDims(m: WindowMeasure | null): { cols: number; rows: number } | null {
  if (m === null) return null;
  const font = m.font ?? TERM_FONT_DEFAULT;
  if (!ok(m.width) || !ok(m.height)) return null;
  const c = m.cell;
  if (c && ok(c.w) && ok(c.h) && ok(c.dpr)) {
    return {
      cols: clamp(cellsThatFit(m.width, c.w, c.dpr), GRID_BOUNDS.minCols, GRID_BOUNDS.maxCols),
      rows: clamp(cellsThatFit(m.height, c.h, c.dpr), GRID_BOUNDS.minRows, GRID_BOUNDS.maxRows),
    };
  }
  if (!ok(m.cellW) || !ok(m.cellH) || !ok(font)) return null;
  return {
    cols: clamp(Math.floor(m.width / (m.cellW * font)), GRID_BOUNDS.minCols, GRID_BOUNDS.maxCols),
    rows: clamp(Math.floor(m.height / (m.cellH * font)), GRID_BOUNDS.minRows, GRID_BOUNDS.maxRows),
  };
}
