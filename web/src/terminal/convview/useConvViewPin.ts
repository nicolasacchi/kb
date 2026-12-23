// Keep the xterm under the reader at its bottom while the reader covers it.
//
// xterm does not follow output while scrolled up, and a wheel over the panel's chrome,
// Shift+PageUp and the phone scroller all still scroll it. While the reader covers it, every
// onScroll that leaves viewportY < baseY schedules scrollToBottom in a MICROTASK. It must never
// run synchronously: a scroll issued inside an onScroll handler is overwritten by the outer
// scroll (measured on xterm 6.0.0, Chromium and Firefox) and the pin would be lost.

import { useEffect, type RefObject } from "react";
import type { ConvTerm } from "./convTerm";

/** Pin `term` to its bottom, now and after every scroll; returns the disposer. */
export function attachConvViewPin(term: ConvTerm): () => void {
  let scheduled = false;
  let live = true;
  const pin = (): void => {
    const b = term.buffer.active;
    if (b.viewportY >= b.baseY || scheduled) return;
    scheduled = true;
    queueMicrotask(() => {
      scheduled = false;
      if (!live) return;
      const a = term.buffer.active;
      if (a.viewportY < a.baseY) term.scrollToBottom();
    });
  };
  const sub = term.onScroll(pin);
  pin();
  return () => {
    live = false;
    sub.dispose();
  };
}

export function useConvViewPin(
  termRef: RefObject<ConvTerm | null>,
  /** The reader covers the terminal (false while it is collapsed: the terminal scrolls by itself then). */
  open: boolean,
  /** Change to re-bind after the Terminal is re-created. */
  bindKey?: unknown,
): void {
  useEffect(() => {
    const term = termRef.current;
    if (!open || !term) return;
    return attachConvViewPin(term);
  }, [termRef, open, bindKey]);
}
