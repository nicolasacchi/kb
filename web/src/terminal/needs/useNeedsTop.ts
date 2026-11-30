// PHONEMIN — where the phone needs-you strip starts: just under the phone header.
//
// The header lives in the panel's portaled Sheet, outside the shell's tree, so the shell
// cannot lay the banner out "below" it. It measures instead: the bottom edge of the header's
// two rows is written to the slot as `--kb-needs-top` (termShell.css reads it, falling back
// to the safe-area inset while no header exists). Layout-neutral reads only; nothing here
// ever resizes anything.

import { useEffect, type RefObject } from "react";

export const NEEDS_TOP_VAR = "--kb-needs-top";
const HEADER_SELECTOR = "[data-kb-term-root] .kb-term-phone__bar, [data-kb-term-root] .kb-term-phone__extra";
/** Frames (about 1.5 s) to keep measuring while the header mounts and the Sheet settles. */
const FIND_FRAMES = 90;

/** The lowest bottom edge among the header rows (px), or null when there is no header. */
export function headerBottom(doc: Document): number | null {
  let bottom: number | null = null;
  for (const el of Array.from(doc.querySelectorAll<HTMLElement>(HEADER_SELECTOR))) {
    const r = el.getBoundingClientRect();
    if (r.width === 0 && r.height === 0) continue;
    bottom = bottom === null ? r.bottom : Math.max(bottom, r.bottom);
  }
  return bottom;
}

/** Keep `--kb-needs-top` on `slot` equal to the phone header's bottom edge while `enabled`. */
export function useNeedsTop(slot: RefObject<HTMLElement | null>, enabled: boolean): void {
  useEffect(() => {
    const el = slot.current;
    if (!enabled || !el) return;
    const apply = (): void => {
      const b = headerBottom(document);
      if (b === null) el.style.removeProperty(NEEDS_TOP_VAR);
      else el.style.setProperty("--kb-needs-top", `${Math.ceil(b)}px`);
    };
    apply();
    let ro: ResizeObserver | null = null;
    const watch = (): void => {
      ro?.disconnect();
      if (typeof ResizeObserver === "undefined") return;
      ro = new ResizeObserver(apply);
      document.querySelectorAll(HEADER_SELECTOR).forEach((h) => ro?.observe(h));
    };
    watch();
    // The header may mount (or remount, a rotation re-parents the panel) after the shell, and the
    // Sheet slides in (a transform changes the box without a resize): keep measuring for about a
    // second and a half, then follow the body's direct children (the Sheet portal), window and
    // viewport resizes and any finished transition.
    const hasRaf = typeof window.requestAnimationFrame === "function";
    let frames = 0;
    let raf = 0;
    const seek = (): void => {
      apply();
      watch();
      frames += 1;
      if (hasRaf && frames < FIND_FRAMES) raf = window.requestAnimationFrame(seek);
    };
    if (hasRaf) raf = window.requestAnimationFrame(seek);
    const mo = typeof MutationObserver === "undefined" ? null : new MutationObserver(() => {
      apply();
      watch();
    });
    mo?.observe(document.body, { childList: true });
    window.addEventListener("resize", apply);
    document.addEventListener("transitionend", apply, true);
    const vv = window.visualViewport;
    vv?.addEventListener("resize", apply);
    return () => {
      if (hasRaf) window.cancelAnimationFrame(raf);
      mo?.disconnect();
      ro?.disconnect();
      window.removeEventListener("resize", apply);
      document.removeEventListener("transitionend", apply, true);
      vv?.removeEventListener("resize", apply);
      el.style.removeProperty(NEEDS_TOP_VAR);
    };
  }, [slot, enabled]);
}
