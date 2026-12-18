// When does a click on a terminal link open it? Pure: no React, no xterm.
import type { MouseMode } from "./altState";

/** A press that moved further than this (px) between mousedown and the click is a drag. */
export const CLICK_SLOP_PX = 4;
/** A plain click opens this long after the release, unless a second press (a double-click) cancels it. */
export const LINK_DEFER_MS = 300;

export interface ClickFacts {
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  /** MouseEvent.detail: 1 single, 2 double, 3 triple click. */
  detail: number;
  /** A non-empty selection existed when the button went down. */
  selectionAtDown: boolean;
  /** A non-empty selection exists now. */
  selectionNow: boolean;
  /** Distance in px between the press and the click. */
  movedPx: number;
  /** The application's mouse reporting mode. */
  mouse: MouseMode;
}

/**
 * Ctrl/Cmd+click always opens (the escape hatch, also while an application reports the mouse).
 * A plain click opens only when it is not part of a selection gesture and the application is
 * not receiving the mouse.
 */
export function shouldOpenLink(f: ClickFacts): boolean {
  if (f.ctrlKey || f.metaKey) return true;
  if (f.mouse !== "none") return false;
  if (f.shiftKey || f.altKey) return false;
  if (f.detail > 1) return false;
  if (f.selectionAtDown || f.selectionNow) return false;
  if (f.movedPx > CLICK_SLOP_PX) return false;
  return true;
}
