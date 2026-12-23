// PHONEMIN — where the phone needs-you strip starts: just under the phone header.
//
// The header lives in the panel's portaled Sheet, outside the shell's tree, so the shell
// cannot lay the banner out "below" it. It measures instead: the bottom edge of the header's
// two rows is written to the slot as `--kb-needs-top` (termShell.css reads it, falling back
// to the safe-area inset while no header exists). Layout-neutral reads only; nothing here
// ever resizes anything.

import { useEffect, type RefObject } from "react";

export const NEEDS_TOP_VAR = "--kb-needs-top";
const HEADER_SELECTOR = "[data-kb-term-root] .kb-term-phone__bar";
/** Frames (about 1.5 s) to keep looking for a header that has not mounted yet. */
const FIND_FRAMES = 90;

/** The lowest bottom edge among these header rows (px), or null when none has a box. */
function bottomOf(rows: Iterable<HTMLElement>): number | null {
  let bottom: number | null = null;
  for (const el of rows) {
    const r = el.getBoundingClientRect();
    if (r.width === 0 && r.height === 0) continue;
    bottom = bottom === null ? r.bottom : Math.max(bottom, r.bottom);
  }
  return bottom;
}

/** The lowest bottom edge among the header rows (px), or null when there is no header. */
export function headerBottom(doc: Document): number | null {
  return bottomOf(doc.querySelectorAll<HTMLElement>(HEADER_SELECTOR));
}

/** Keep `--kb-needs-top` on `slot` equal to the phone header's bottom edge while `enabled`. */
export function useNeedsTop(slot: RefObject<HTMLElement | null>, enabled: boolean): void {
  useEffect(() => {
    const el = slot.current;
    if (!enabled || !el) return;
    let watched: HTMLElement[] = [];
    /** Measure the header now in the document and follow its rows. True once there is a header. */
    const track = (): boolean => {
      const rows = document.querySelectorAll<HTMLElement>(HEADER_SELECTOR);
      const b = bottomOf(rows);
      if (b === null) el.style.removeProperty(NEEDS_TOP_VAR);
      // The literal (not NEEDS_TOP_VAR) is what the css-vars lint reads as this property's declaration.
      else el.style.setProperty("--kb-needs-top", `${Math.ceil(b)}px`);
      let same = rows.length === watched.length;
      for (let i = 0; same && i < rows.length; i += 1) same = rows[i] === watched[i];
      if (!same) {
        watched = Array.from(rows);
        ro?.disconnect();
        for (const row of watched) ro?.observe(row);
      }
      return rows.length > 0;
    };
    // ONE observer for the effect's lifetime: `track` re-points it when the header rows change
    // (a rotation re-parents the panel), it is never rebuilt.
    const ro = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(track);
    // The header may mount after the shell: look for it a frame at a time for about a second
    // and a half, and stop at the frame that finds it. From then on (and for a header that
    // appears later still, or is remounted) the observer above, the body's direct children
    // (the Sheet portal), window and viewport resizes and any finished transition say when to
    // measure again; nothing polls.
    const hasRaf = typeof window.requestAnimationFrame === "function";
    let frames = 0;
    let raf = 0;
    const seek = (): void => {
      raf = 0;
      frames += 1;
      if (!track() && frames < FIND_FRAMES) raf = window.requestAnimationFrame(seek);
    };
    if (!track() && hasRaf) raf = window.requestAnimationFrame(seek);
    const mo = typeof MutationObserver === "undefined" ? null : new MutationObserver(track);
    mo?.observe(document.body, { childList: true });
    window.addEventListener("resize", track);
    document.addEventListener("transitionend", track, true);
    const vv = window.visualViewport;
    vv?.addEventListener("resize", track);
    return () => {
      if (raf !== 0) window.cancelAnimationFrame(raf);
      mo?.disconnect();
      ro?.disconnect();
      window.removeEventListener("resize", track);
      document.removeEventListener("transitionend", track, true);
      vv?.removeEventListener("resize", track);
      el.style.removeProperty(NEEDS_TOP_VAR);
    };
  }, [slot, enabled]);
}
