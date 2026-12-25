import { useLayoutEffect, useState, type RefObject } from "react";
import { useVirtualizer, type Virtualizer } from "@tanstack/react-virtual";
import { offsetInPage, pageScroller } from "../lib/pageScroller";

export type PageVirtualizerOptions = {
  count: number;
  estimateSize: (index: number) => number;
  overscan: number;
  /** The element the rows are positioned in. */
  listRef: RefObject<HTMLElement | null>;
};

// A virtualizer for a list that scrolls with the page. The page's scroller is `.view` (lib/pageScroller.ts), never the
// window: a window virtualizer would draw the first rows only, whatever the reader scrolls to.
export function usePageVirtualizer({ count, estimateSize, overscan, listRef }: PageVirtualizerOptions): {
  virtualizer: Virtualizer<HTMLElement, HTMLDivElement>;
  scrollMargin: number;
} {
  const [scrollMargin, setScrollMargin] = useState(0);

  useLayoutEffect(() => {
    const el = listRef.current;
    if (!el) return;
    const page = pageScroller();
    const update = () => setScrollMargin(Math.round(offsetInPage(el, page)));
    const sizes = new ResizeObserver(update);
    // What stands above the list (front page, chips, notes) loads after it and moves it without changing its size.
    const parents: Element[] = [];
    for (let at: Element = el; at.parentElement && at.parentElement !== page && parents.length < 4; at = at.parentElement) {
      parents.push(at.parentElement);
    }
    const watch = () => {
      for (let at: Element = el, i = 0; i < parents.length; at = parents[i], i++) {
        for (let s = at.previousElementSibling; s; s = s.previousElementSibling) sizes.observe(s);
      }
      update();
    };
    const added = new MutationObserver(watch);
    for (const p of parents) added.observe(p, { childList: true });
    sizes.observe(el);
    watch();
    window.addEventListener("resize", update);
    return () => {
      sizes.disconnect();
      added.disconnect();
      window.removeEventListener("resize", update);
    };
  }, [listRef]);

  const virtualizer = useVirtualizer<HTMLElement, HTMLDivElement>({
    count,
    estimateSize,
    overscan,
    scrollMargin,
    getScrollElement: pageScroller,
    // Before the scroller is measured, and where there is none, the window's size is the best guess.
    initialRect: typeof window === "undefined" ? undefined : { width: window.innerWidth, height: window.innerHeight },
    // A list that appears on a page already scrolled must not pull it back to the top.
    initialOffset: () => pageScroller()?.scrollTop ?? 0,
  });
  return { virtualizer, scrollMargin };
}
