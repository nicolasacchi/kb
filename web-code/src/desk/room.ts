// How much room the window gives the two side panels.
//
// Two panels beside the code cost a third of a 1024 px window, and the code
// is what the window is for. So a narrow window shows at most one of them:
// the inspector gives way first (its stripe still names every tab), the file
// tree second. Opening one puts the other away.
//
// None of this is saved. The saved desk (`deskState.ts`) is what the operator
// chose for a window with room; a narrow window only hides part of it, and a
// wide one brings it back exactly as it was. Pure: the window width is a
// parameter.

import type { DeskRegionId } from "./deskState";

export type DeskSide = Extract<DeskRegionId, "dock" | "rail">;

/// `wide`: both panels, as saved. `one-side`: the tree, until the inspector is
/// asked for. `code-only`: neither, until one is asked for.
export type DeskRoom = "wide" | "one-side" | "code-only";

/// What was asked for in a narrow window. `null`: nothing yet, so the room's
/// own default. `"none"`: the panel that was showing was put away.
export type NarrowSide = DeskSide | "none" | null;

/// Below this the default desk leaves the code under 80 columns with both
/// panels open. 1280 px is the reference window and must stay above it.
export const WIDE_MIN_PX = 1180;
/// Below this one panel is already too much to give away unasked.
export const ONE_SIDE_MIN_PX = 960;
/// A panel that has the side to itself is never narrower than this: the saved
/// share of a narrow window would cut every name in it.
export const NARROW_SIDE_MIN_PX = 220;

export function deskRoom(windowWidth: number): DeskRoom {
  if (windowWidth >= WIDE_MIN_PX) return "wide";
  return windowWidth >= ONE_SIDE_MIN_PX ? "one-side" : "code-only";
}

/// Whether `side` is out of sight in this room. `savedCollapsed` is the saved
/// desk's own answer, which decides alone while there is room and for the tree
/// as long as nothing was asked for.
export function sideHidden(
  room: DeskRoom,
  asked: NarrowSide,
  side: DeskSide,
  savedCollapsed: boolean,
): boolean {
  if (room === "wide") return savedCollapsed;
  if (asked !== null) return asked !== side;
  return side === "rail" || room === "code-only" || savedCollapsed;
}

/// The share (percent) a visible side takes, given its saved share and the
/// width of the row the panels sit in.
export function sidePercent(room: DeskRoom, savedPercent: number, rowWidth: number): number {
  if (room === "wide" || !(rowWidth > 0)) return savedPercent;
  return Math.min(45, Math.max(savedPercent, (NARROW_SIDE_MIN_PX / rowWidth) * 100));
}
