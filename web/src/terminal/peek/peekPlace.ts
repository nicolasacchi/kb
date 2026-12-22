// TERMUI — where the peek card goes: beside (or below) its trigger, always
// fully inside the viewport. Pure geometry in viewport pixels (the card is
// `position: fixed`): no DOM, no React.

import type { PeekRect, PeekSide } from "./peekControl";

export interface PeekBox {
  width: number;
  height: number;
}

/** Space between the trigger and the card. */
export const PEEK_GAP = 8;
/** Space kept between the card and the viewport edge. */
export const PEEK_EDGE = 8;

/**
 * The card's `left`/`top`. The asked side wins when the card fits there, the
 * opposite side when only that one fits; then the result is clamped, so a
 * card that fits nowhere still starts inside the viewport.
 */
export function placePeek(
  rect: PeekRect,
  side: PeekSide,
  card: PeekBox,
  viewport: PeekBox,
): { left: number; top: number } {
  const clampX = (x: number): number =>
    Math.round(Math.max(PEEK_EDGE, Math.min(x, viewport.width - PEEK_EDGE - card.width)));
  const clampY = (y: number): number =>
    Math.round(Math.max(PEEK_EDGE, Math.min(y, viewport.height - PEEK_EDGE - card.height)));

  if (side === "below") {
    const under = rect.bottom + PEEK_GAP;
    const over = rect.top - PEEK_GAP - card.height;
    const fitsUnder = under + card.height <= viewport.height - PEEK_EDGE;
    return { left: clampX(rect.left), top: clampY(fitsUnder || over < PEEK_EDGE ? under : over) };
  }

  const onRight = rect.right + PEEK_GAP;
  const onLeft = rect.left - PEEK_GAP - card.width;
  const fitsRight = onRight + card.width <= viewport.width - PEEK_EDGE;
  const fitsLeft = onLeft >= PEEK_EDGE;
  const useRight = side === "right" ? fitsRight || !fitsLeft : fitsRight && !fitsLeft;
  return { left: clampX(useRight ? onRight : onLeft), top: clampY(rect.top) };
}
