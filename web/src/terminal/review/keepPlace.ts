// The reading place of the To review page. A card above the one being read can leave (its agent works again, it was
// looked at in another window) or grow (its text arrives), and what is read must stay where it is. Not every
// browser does that by itself, so the page does it, and the stylesheet turns the browser's own way off.

import { useCallback, useEffect, useRef, type RefObject } from "react";

/** What scrolls the page: the app's own box around a route. */
export function scrollerOf(el: Element): HTMLElement | null {
  return el.closest<HTMLElement>(".view");
}

/**
 * Keeps the first card in sight where it is while the cards of `page` (`[data-review-card]`) change. Returns what
 * brings a card's top into sight when it is above it; use it for every move of the page's own.
 */
export function useKeepPlace(page: RefObject<HTMLElement | null>): (card: Element | null) => void {
  const note = useRef<() => void>(() => undefined);
  useEffect(() => {
    const root = page.current;
    const scroller = root === null ? null : scrollerOf(root);
    if (root === null || scroller === null || typeof ResizeObserver === "undefined") return;
    let seen: Array<{ card: Element; top: number }> = [];
    const look = (): void => {
      const edge = scroller.getBoundingClientRect().top;
      seen = [];
      for (const card of root.querySelectorAll("[data-review-card]")) {
        const { top, bottom } = card.getBoundingClientRect();
        if (bottom > edge) seen.push({ card, top });
      }
    };
    look();
    note.current = look;
    // Runs after the layout and before the frame is painted: the reader sees no jump.
    const ro = new ResizeObserver(() => {
      const at = seen.find((s) => s.card.isConnected);
      // At the top of the page nothing is being read past: what comes there may show.
      if (at !== undefined && scroller.scrollTop > 0) {
        const moved = at.card.getBoundingClientRect().top - at.top;
        if (Math.abs(moved) >= 1) scroller.scrollTop += moved;
      }
      look();
    });
    ro.observe(root);
    scroller.addEventListener("scroll", look, { passive: true });
    return () => {
      note.current = () => undefined;
      ro.disconnect();
      scroller.removeEventListener("scroll", look);
    };
  }, [page]);

  return useCallback((card: Element | null): void => {
    if (card === null) return;
    const edge = scrollerOf(card)?.getBoundingClientRect().top ?? 0;
    if (card.getBoundingClientRect().top < edge) card.scrollIntoView?.({ block: "start" });
    note.current();
  }, []);
}
