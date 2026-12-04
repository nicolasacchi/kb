// CVTRIG - the over-scroll close rule of the Conversation view.
//
// At the end of the list, wheel-down delta of at least 60 px closes the view,
// counted only from wheel events that BEGIN after the list has been at its end
// for 250 ms with no wheel input: the inertia of the gesture that carried the
// list to its end never counts. Pure state machine; the clock is injected.

export const OVERSCROLL_PX = 60;
export const OVERSCROLL_QUIET_MS = 250;

export interface OverscrollGate {
  /** The list is at its end (idempotent while it stays there). */
  atEnd(): void;
  /** One wheel event; `deltaY` in CSS PIXELS (the caller converts deltaMode 1/2); true = close the view. */
  wheel(deltaY: number): boolean;
  /** The list left its end. */
  reset(): void;
}

export function createOverscrollGate(now: () => number = () => performance.now()): OverscrollGate {
  let atEndSince: number | null = null;
  let lastWheelAt: number | null = null;
  let counting = false;
  let acc = 0;

  return {
    atEnd() {
      if (atEndSince === null) atEndSince = now();
    },
    wheel(deltaY) {
      const t = now();
      const prev = lastWheelAt;
      lastWheelAt = t;
      if (atEndSince === null || !Number.isFinite(deltaY)) {
        counting = false;
        acc = 0;
        return false;
      }
      const quietFrom = prev === null ? atEndSince : Math.max(atEndSince, prev);
      if (t - quietFrom >= OVERSCROLL_QUIET_MS) {
        counting = true;
        acc = 0;
      }
      if (!counting) return false;
      acc = deltaY > 0 ? acc + deltaY : 0;
      return acc >= OVERSCROLL_PX;
    },
    reset() {
      atEndSince = null;
      counting = false;
      acc = 0;
    },
  };
}
