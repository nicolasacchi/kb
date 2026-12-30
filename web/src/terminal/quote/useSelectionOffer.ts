// QUOTE - the page's selection inside a box, as something to quote: its text, and where the button goes. It reads the
// selection and never changes it.

import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { placeQuote, type Spot } from "./QuoteButton";

export interface SelectionOffer {
  text: string;
  /** Null: the end of the selection is out of sight, or the button has a fixed place. */
  at: Spot | null;
}

/** A selection that moves (the keyboard, a phone's handles) is read once it rests this long. */
const REST_MS = 60;
/** On a phone the tap on the button may take the selection away before the click comes: the text is kept this long. */
export const KEEP_MS = 1_500;

function spotOf(range: Range, root: HTMLElement): Spot | null {
  const rects = typeof range.getClientRects === "function" ? Array.from(range.getClientRects()) : [];
  const end = rects.filter((r) => r.width > 0).at(-1);
  if (!end) return null;
  const room = root.querySelector(".kb-convview__scroll") ?? root;
  return placeQuote(end, root.getBoundingClientRect(), room.getBoundingClientRect());
}

/** The selection inside `root`. `keep`: a phone. `read` gives its text ("" = nothing to quote); it keeps its identity. */
export function useSelectionOffer(root: RefObject<HTMLElement | null>, read: (range: Range) => string, keep: boolean): [SelectionOffer | null, () => void] {
  const [offer, setOffer] = useState<SelectionOffer | null>(null);
  const has = useRef(false);
  has.current = offer !== null;
  const drop = useCallback((): void => setOffer(null), []);

  useEffect(() => {
    const el = root.current;
    if (!el) return;
    let timer = 0;
    let frame = 0;
    let dragging = false;
    const later = (fn: () => void, ms: number): void => {
      window.clearTimeout(timer);
      timer = window.setTimeout(fn, ms);
    };
    const mine = (): Range | null => {
      const sel = document.getSelection();
      if (!sel || sel.isCollapsed || sel.rangeCount === 0) return null;
      const range = sel.getRangeAt(0);
      return el.contains(range.commonAncestorContainer) ? range : null;
    };
    const look = (): void => {
      const range = mine();
      const text = range === null ? "" : read(range);
      if (range !== null && text !== "") setOffer({ text, at: keep ? null : spotOf(range, el) });
      else if (keep) later(drop, KEEP_MS);
      else drop();
    };
    const onSelection = (): void => {
      if (dragging) return;
      if (!keep && has.current && mine() === null) return drop();
      later(look, REST_MS);
    };
    const onDown = (e: PointerEvent): void => {
      if (keep || e.button !== 0 || (e.target instanceof Element && e.target.closest(".kb-quote"))) return;
      // While the mouse draws a selection the button would stand in its way.
      dragging = true;
      drop();
    };
    const onUp = (): void => {
      if (!dragging) return;
      dragging = false;
      later(look, 0);
    };
    // No pointerup comes for a press on a scrollbar: the button that is up says the same.
    const onHover = (e: PointerEvent): void => {
      if (dragging && e.buttons === 0) onUp();
    };
    const onMove = (): void => {
      if (keep || !has.current || frame !== 0) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        const range = mine();
        if (range !== null) setOffer((cur) => cur && { text: cur.text, at: spotOf(range, el) });
      });
    };
    document.addEventListener("selectionchange", onSelection);
    el.addEventListener("pointerdown", onDown, true);
    window.addEventListener("pointerup", onUp, true);
    window.addEventListener("pointercancel", onUp, true);
    window.addEventListener("pointermove", onHover, true);
    el.addEventListener("scroll", onMove, true);
    window.addEventListener("resize", onMove);
    return () => {
      window.clearTimeout(timer);
      if (frame !== 0) cancelAnimationFrame(frame);
      document.removeEventListener("selectionchange", onSelection);
      el.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("pointerup", onUp, true);
      window.removeEventListener("pointercancel", onUp, true);
      window.removeEventListener("pointermove", onHover, true);
      el.removeEventListener("scroll", onMove, true);
      window.removeEventListener("resize", onMove);
    };
  }, [root, read, keep, drop]);

  return [offer, drop];
}
