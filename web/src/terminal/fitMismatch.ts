// TERMUI - when the terminal's grid does not match the window it is shown in. Pure: the numbers of
// the last SETTLED fit in, the answer out. No DOM, no React.
//
// "Fit to window" is exact, and a grid the web owns (or nobody does) follows the window by itself:
// when the terminal is opened or switched to, when the window, the side panels or the text size
// change, on full screen and after a launch from this window. What is left is a grid somebody else
// chose (a local attach): it leaves a band of the window empty, or it is larger than the window and
// scrolls. The Fit icon is the remedy; this says when to point at it.

import type { FitResult } from "./fit";

/** What a settled fit left around the grid. */
export interface SettledFit {
  /** The host's box minus the screen's, in CSS px: negative on a cropped axis. */
  right: number;
  bottom: number;
  /** One rendered cell, in CSS px: the screen's box divided by the grid. */
  cellW: number;
  cellH: number;
  /** The grid that was on screen. */
  cols: number;
  rows: number;
  /** The fit itself said an axis does not fit at the smallest font. */
  cropped: boolean;
}

/** The panel's fit state: the last pass's font and crop, and the last SETTLED measure (null: none yet, or nothing rendered). */
export interface PanelFit extends FitResult {
  settled: SettledFit | null;
}

export type FitMismatch = "unused" | "cropped";

/** Unused room counts from this many whole rows under the last row... */
export const UNUSED_ROWS = 3;
/** ...or this many whole columns beside the last column. Less is what an exact fit can leave on a busy window edge. */
export const UNUSED_COLS = 10;

/**
 * A take's resize reaches the stream after the request's answer, by a network's width. The mark
 * waits this long after a grid request for the grid to follow before it believes the old grid
 * again, so a Fit that worked never shows the mark once more on its way out.
 */
export const GRID_FOLLOW_MS = 800;

/** Why, as the tail of "Fit to window: ...". */
export const MISMATCH_WHY: Record<FitMismatch, string> = {
  unused: "the grid leaves room unused in this window",
  cropped: "the grid is larger than this window",
};

/** The reason when the size is one that another browser chose and still has open (`gridOwner.ts`). */
export const ELSEWHERE_WHY = "another browser that is open chose this size";

export function mismatchWhy(m: FitMismatch, elsewhere: boolean): string {
  return elsewhere ? ELSEWHERE_WHY : MISMATCH_WHY[m];
}

/** The same reason as a sentence of its own (a menu row's hint, an accessible description). */
export function mismatchSentence(m: FitMismatch, elsewhere = false): string {
  const why = mismatchWhy(m, elsewhere);
  return why.charAt(0).toUpperCase() + why.slice(1);
}

/**
 * The settled measure from what the fit wrote on the host (`data-kb-term-slack="<right>x<bottom>"`,
 * `fitHost.ts`), the host's client box and the rendered grid. Null when any of them is missing or
 * cannot be a rendered screen.
 */
export function settledSlack(
  slack: string | null | undefined,
  host: { width: number; height: number },
  grid: { cols: number; rows: number },
): Omit<SettledFit, "cropped"> | null {
  const m = /^(-?\d+)x(-?\d+)$/.exec(slack ?? "");
  if (!m || !(grid.cols > 0) || !(grid.rows > 0)) return null;
  const right = Number(m[1]);
  const bottom = Number(m[2]);
  const cellW = (host.width - right) / grid.cols;
  const cellH = (host.height - bottom) / grid.rows;
  if (!(cellW > 0) || !(cellH > 0) || !Number.isFinite(cellW) || !Number.isFinite(cellH)) return null;
  return { right, bottom, cellW, cellH, cols: grid.cols, rows: grid.rows };
}

const sameSettled = (a: SettledFit | null, b: SettledFit | null): boolean =>
  a === b ||
  (a !== null &&
    b !== null &&
    a.right === b.right &&
    a.bottom === b.bottom &&
    a.cellW === b.cellW &&
    a.cellH === b.cellH &&
    a.cols === b.cols &&
    a.rows === b.rows &&
    a.cropped === b.cropped);

/**
 * The fit state after a settle: the last pass's result (`prev`) with this settled measure. The same
 * object when nothing changed, so a settle that found what the last one found re-renders nothing.
 */
export function settleFit(prev: PanelFit | null, slack: Omit<SettledFit, "cropped"> | null): PanelFit | null {
  if (prev === null) return null;
  const settled = slack ? { ...slack, cropped: prev.cropped.x || prev.cropped.y } : null;
  return sameSettled(prev.settled, settled) ? prev : { ...prev, settled };
}

/**
 * Whether a settled fit left the grid not matching the window: cropped on either axis (the fit said
 * so, or the screen is larger than the host), or at least `UNUSED_ROWS` cell heights under the last
 * row, or at least `UNUSED_COLS` cell widths beside the last column. Null for a match, and for
 * numbers that are missing or cannot be a measure.
 */
export function fitMismatch(s: SettledFit | null | undefined): FitMismatch | null {
  if (!s) return null;
  if (![s.right, s.bottom, s.cellW, s.cellH].every(Number.isFinite) || !(s.cellW > 0) || !(s.cellH > 0)) return null;
  if (s.cropped || s.right < 0 || s.bottom < 0) return "cropped";
  if (s.bottom >= UNUSED_ROWS * s.cellH || s.right >= UNUSED_COLS * s.cellW) return "unused";
  return null;
}

/**
 * The mismatch the Fit icon shows NOW. Only a settled fit of the grid that is still the terminal's
 * counts: nothing while the stream is not live (connecting, reconnecting, ended), nothing while a
 * grid request is in flight (`busy`: the caller keeps it up until the stream had time to follow
 * with the new grid), and nothing from a measure of a grid that has since changed (the next settle
 * decides). So between a Fit and the settle that follows it the mark is off, never on again.
 */
export function fitAttention(
  s: SettledFit | null | undefined,
  now: { live: boolean; busy: boolean; grid: { cols: number; rows: number } | null },
): FitMismatch | null {
  if (!s || !now.live || now.busy || now.grid === null) return null;
  if (now.grid.cols !== s.cols || now.grid.rows !== s.rows) return null;
  return fitMismatch(s);
}
