// A tap for a button that sits in a row that scrolls sideways (key bar, answers).
//
// The action runs on `click`, never on contact: the browser sends no click after a
// scroll, so a swipe that starts on a key scrolls the row and sends nothing.
// `preventDefault()` on `pointerdown` AND `mousedown` still keeps the focus (and
// the soft keyboard) where it was; neither of them cancels the click.
//
// `act` is the one the button had when the finger went down, so an answer names the
// prompt that was touched, not one drawn under the finger afterwards. A click that
// lands on another button than the one touched (the row moved in between) does nothing.
//
// `named`: an icon button that shows its name on a long press. A press that long
// was for the name, so a click that still follows it is swallowed. The name does not
// come up when something scrolls meanwhile (`useLongPressLabel`: the terminal with new
// output does), and then the press is a slow tap like any other.

import { useCallback, useEffect, useRef } from "react";
import { LONG_PRESS_MS, LONG_PRESS_SLOP } from "@kb/ui/useLongPressLabel";

interface Gesture {
  id: string;
  act: () => void;
  x: number;
  y: number;
  /** Stops waiting for the name; null once it showed or cannot any more. */
  stop: (() => void) | null;
  /** Held long enough for the name to show. */
  held: boolean;
  /** When the finger lifted (`performance.now()`); null while it is down. */
  liftedAt: number | null;
}

/** The click of a tap follows the lift at once. A later one is not of that press: many long presses get none. */
const CLICK_WITHIN_MS = 1000;

interface Point {
  clientX: number;
  clientY: number;
}

export interface TapHandlers {
  onPointerDown: (e: Point & { pointerType: string; preventDefault(): void }) => void;
  onPointerMove: (e: Point) => void;
  onPointerUp: () => void;
  onPointerCancel: () => void;
  onMouseDown: (e: { preventDefault(): void }) => void;
  onClick: () => void;
}

function stopWait(g: Gesture | null): void {
  g?.stop?.();
}

function waitForName(g: Gesture): void {
  const stop = (): void => {
    clearTimeout(timer);
    window.removeEventListener("scroll", stop, true);
    g.stop = null;
  };
  const timer = setTimeout(() => {
    stop();
    g.held = true;
  }, LONG_PRESS_MS);
  window.addEventListener("scroll", stop, true);
  g.stop = stop;
}

/** One per component; call the result once per button, with an id of its own among them. */
export function useTapPress(): (id: string, act: () => void, named?: boolean) => TapHandlers {
  const gesture = useRef<Gesture | null>(null);
  useEffect(() => () => stopWait(gesture.current), []);
  return useCallback((id: string, act: () => void, named = false): TapHandlers => {
    const drop = (): void => {
      stopWait(gesture.current);
      gesture.current = null;
    };
    return {
      onPointerDown: (e) => {
        e.preventDefault();
        drop();
        const g: Gesture = { id, act, x: e.clientX, y: e.clientY, stop: null, held: false, liftedAt: null };
        if (named && e.pointerType !== "mouse") waitForName(g);
        gesture.current = g;
      },
      onPointerMove: (e) => {
        const g = gesture.current;
        if (g && Math.hypot(e.clientX - g.x, e.clientY - g.y) > LONG_PRESS_SLOP) stopWait(g);
      },
      onPointerUp: () => {
        const g = gesture.current;
        stopWait(g);
        if (g) g.liftedAt = performance.now();
      },
      onPointerCancel: drop,
      onMouseDown: (e) => e.preventDefault(),
      onClick: () => {
        const g = gesture.current;
        drop();
        // A click of its own (assistive tech sends one without a press): the current action.
        if (g === null || (g.liftedAt !== null && performance.now() - g.liftedAt > CLICK_WITHIN_MS)) act();
        else if (g.id === id && !g.held) g.act();
      },
    };
  }, []);
}
