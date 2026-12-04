// CVTRIG - where the Conversation view sits over the live xterm.
//
// The view spans the pane width from the pane's top down to the top of the
// strip, which is measured from the xterm SCREEN (the fit leaves slack on one
// axis, so a pane-bottom anchor would be wrong). Pure: callers pass measured
// rects.

import type { Rect } from "./convTerm";

export interface OverlayBoxIn {
  paneRect: Rect;
  screenRect: Rect;
  rows: number;
  stripRows: number;
  minViewPx: number;
  /**
   * Rows of the strip that must stay visible (the prompt box's floor). The
   * strip beyond it is capped so the view keeps `minViewPx`; the floor itself
   * is never capped, so a floor that leaves less than `minViewPx` returns null.
   * MANDATORY whenever a rule floor exists (CVVIEW must pass `floorRows`):
   * without it an oversized strip is only capped and never closes the view.
   */
  floorRows?: number;
}

/** `{height}` of the view in px, or null when it cannot keep `minViewPx` (raw scrolling then). */
export function overlayBox(i: OverlayBoxIn): { height: number } | null {
  const { paneRect, screenRect, rows, minViewPx } = i;
  if (!(rows > 0) || !(screenRect.height > 0)) return null;
  const cellPx = screenRect.height / rows;
  const containerH = paneRect.height;
  const floorPx = Math.max(0, i.floorRows ?? 0) * cellPx;
  if (containerH - floorPx < minViewPx) return null;
  const stripPx = Math.min(Math.max(0, i.stripRows) * cellPx, containerH - minViewPx);
  const height = screenRect.top - paneRect.top + rows * cellPx - stripPx;
  return height > 0 ? { height } : null;
}
