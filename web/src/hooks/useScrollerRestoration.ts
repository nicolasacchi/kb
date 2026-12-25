import { useLayoutEffect, type RefObject } from "react";

// `useScrollRestoration` for a page that scrolls an element of its own instead
// of the window. Same rule: the slot is keyed on the full URL (path + query),
// lives in sessionStorage, and is written when the page goes away. The prefix
// differs from the window's, because a phone scrolls the window on the same URL
// and the element, which never moved there, would store 0 over it.
const PREFIX = "kb:scroll-in:";

/**
 * `ready`: the rows are drawn. Until then the element is too short to reach the
 * stored offset, and what it reports must not be stored either.
 */
export function useScrollerRestoration(ref: RefObject<HTMLElement | null>, key: string, ready: boolean): void {
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || !ready) return;
    const slot = PREFIX + key;
    const saved = Number(sessionStorage.getItem(slot));
    if (saved > 0 && el.scrollTop === 0) el.scrollTop = saved;
    let top = el.scrollTop;
    // The element may be gone from the page by the time the cleanup runs: remember the offset as it moves.
    const onScroll = () => {
      top = el.scrollTop;
    };
    const persist = () => sessionStorage.setItem(slot, String(Math.round(top)));
    el.addEventListener("scroll", onScroll, { passive: true });
    window.addEventListener("pagehide", persist);
    return () => {
      el.removeEventListener("scroll", onScroll);
      window.removeEventListener("pagehide", persist);
      persist();
    };
  }, [ref, key, ready]);
}
