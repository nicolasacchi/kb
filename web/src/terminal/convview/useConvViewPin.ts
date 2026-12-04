// CVTRIG - keep the hidden xterm pinned to the bottom while the Conversation
// view is open.
//
// xterm does not follow output while scrolled up, and wheel-over-chrome,
// Shift+PageUp and the phone scroller all still scroll it. While open, every
// onScroll that leaves viewportY < baseY schedules scrollToBottom in a
// MICROTASK under the programmatic flag. It must never run synchronously: a
// scroll issued inside an onScroll handler is overwritten by the outer scroll
// (measured on xterm 6.0.0, Chromium and Firefox) and the re-pin would be lost.

import { useEffect, type RefObject } from "react";
import type { ConvTerm } from "./convTerm";

type Programmatic = (fn: () => void) => void;

const direct: Programmatic = (fn) => fn();

/** Subscribe the re-pin to `term`; returns the disposer. */
export function attachConvViewPin(term: ConvTerm, noteProgrammatic: Programmatic = direct): () => void {
  let scheduled = false;
  let live = true;
  const sub = term.onScroll(() => {
    const b = term.buffer.active;
    if (b.viewportY >= b.baseY || scheduled) return;
    scheduled = true;
    queueMicrotask(() => {
      scheduled = false;
      if (!live) return;
      const a = term.buffer.active;
      if (a.viewportY < a.baseY) noteProgrammatic(() => term.scrollToBottom());
    });
  });
  return () => {
    live = false;
    sub.dispose();
  };
}

export function useConvViewPin(
  termRef: RefObject<ConvTerm | null>,
  open: boolean,
  noteProgrammatic?: Programmatic,
  /** Change to re-bind after the Terminal is re-created. */
  bindKey?: unknown,
): void {
  useEffect(() => {
    const term = termRef.current;
    if (!open || !term) return;
    return attachConvViewPin(term, noteProgrammatic);
  }, [termRef, open, noteProgrammatic, bindKey]);
}
