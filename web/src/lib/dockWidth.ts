// The reader dock's width: what the reader chose by dragging its edge, kept in
// this browser. Pure, so the limits and the keys are tested without a layout.

export const DOCK_DEFAULT = 360;
/** Under this the rail's icons and the comments head no longer fit one line. */
export const DOCK_MIN = 300;
export const DOCK_MAX = 640;
const STEP = 16;
export const DOCK_WIDTH_KEY = "kb:dock-width";

/** The widest dock for this window: never more than half of it. */
export function dockMax(windowPx: number): number {
  return Math.max(DOCK_MIN, Math.min(DOCK_MAX, Math.floor(windowPx / 2)));
}

export function clampDock(px: number, windowPx: number): number {
  return Math.round(Math.min(dockMax(windowPx), Math.max(DOCK_MIN, px)));
}

/** The width after `key`, or null when it is not one of the edge's keys. The edge is the dock's LEFT one: Left widens. */
export function dockForKey(key: string, px: number, windowPx: number): number | null {
  switch (key) {
    case "ArrowLeft":
      return clampDock(px + STEP, windowPx);
    case "ArrowRight":
      return clampDock(px - STEP, windowPx);
    case "Home":
      return DOCK_MIN;
    case "End":
      return dockMax(windowPx);
    default:
      return null;
  }
}

export function readDockWidth(): number {
  try {
    const n = Number(localStorage.getItem(DOCK_WIDTH_KEY));
    return Number.isFinite(n) && n >= DOCK_MIN && n <= DOCK_MAX ? Math.round(n) : DOCK_DEFAULT;
  } catch {
    return DOCK_DEFAULT;
  }
}

export function writeDockWidth(px: number): void {
  try {
    if (px === DOCK_DEFAULT) localStorage.removeItem(DOCK_WIDTH_KEY);
    else localStorage.setItem(DOCK_WIDTH_KEY, String(px));
  } catch {
    // Storage denied: the width holds until the next reload.
  }
}
