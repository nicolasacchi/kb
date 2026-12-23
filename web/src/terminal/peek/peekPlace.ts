// TERMUI — where the peek card goes: beside (or below) its trigger, inside the
// viewport, and NEVER over the trigger on the axis it was placed along: when
// the card fits on neither side it takes the roomier one and is capped to that
// room (the caller applies the cap; the screen tail gives way). Pure geometry
// in viewport pixels (the card is `position: fixed`): no DOM, no React.

import type { PeekRect, PeekSide } from "./peekControl";

export interface PeekBox {
  width: number;
  height: number;
}

export interface PeekPlacement {
  left: number;
  top: number;
  /** The most the card may measure; a card that wants more is cut to it. */
  maxWidth: number;
  maxHeight: number;
}

/** Space between the trigger and the card. */
export const PEEK_GAP = 8;
/** Space kept between the card and the viewport edge. */
export const PEEK_EDGE = 8;

/**
 * One axis. `lo`/`hi` are the trigger's edges, `size` what the card wants,
 * `extent` the viewport's length; `after` asks for the far side (right, below).
 * The asked side wins when the card fits there, the other when only that one
 * fits, the roomier one when neither does. Returns the card's start on the
 * axis and its cap. With no room on either side (the trigger spans the
 * viewport) the card cannot avoid it: it is clamped into the viewport instead.
 */
function along(lo: number, hi: number, size: number, extent: number, after: boolean): { start: number; cap: number } {
  // Whole pixels, rounded away from the trigger; a trigger partly outside the
  // viewport still leaves the card inside it.
  const farStart = Math.max(PEEK_EDGE, Math.ceil(hi) + PEEK_GAP);
  const nearEnd = Math.min(extent - PEEK_EDGE, Math.floor(lo) - PEEK_GAP);
  const farRoom = extent - PEEK_EDGE - farStart;
  const nearRoom = nearEnd - PEEK_EDGE;
  if (farRoom <= 0 && nearRoom <= 0) {
    const cap = Math.max(0, extent - 2 * PEEK_EDGE);
    const want = after ? farStart : nearEnd - size;
    return { start: Math.max(PEEK_EDGE, Math.min(want, extent - PEEK_EDGE - Math.min(size, cap))), cap };
  }
  const fitsFar = size <= farRoom;
  const fitsNear = size <= nearRoom;
  let far: boolean;
  if (fitsFar !== fitsNear) far = fitsFar;
  else if (fitsFar) far = after;
  // Neither fits: the roomier side, the asked one on a tie.
  else far = after ? farRoom >= nearRoom : farRoom > nearRoom;
  return far ? { start: farStart, cap: farRoom } : { start: nearEnd - Math.min(size, nearRoom), cap: nearRoom };
}

/** The other axis: aligned to the trigger's start, then pulled back inside the viewport. */
function across(lo: number, size: number, extent: number): { start: number; cap: number } {
  const cap = Math.max(0, extent - 2 * PEEK_EDGE);
  return { start: Math.round(Math.max(PEEK_EDGE, Math.min(lo, extent - PEEK_EDGE - Math.min(size, cap)))), cap };
}

/**
 * The card's position and caps. `card` is the size the card WANTS (measured
 * without the caps), so a capped card is not mistaken for one that fits.
 */
export function placePeek(rect: PeekRect, side: PeekSide, card: PeekBox, viewport: PeekBox): PeekPlacement {
  if (side === "below") {
    const y = along(rect.top, rect.bottom, card.height, viewport.height, true);
    const x = across(rect.left, card.width, viewport.width);
    return { left: x.start, top: y.start, maxWidth: x.cap, maxHeight: y.cap };
  }
  const x = along(rect.left, rect.right, card.width, viewport.width, side === "right");
  const y = across(rect.top, card.height, viewport.height);
  return { left: x.start, top: y.start, maxWidth: x.cap, maxHeight: y.cap };
}
