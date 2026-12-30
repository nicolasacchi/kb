import { useEffect, useLayoutEffect, type RefObject } from "react";
import { pageScroller } from "../lib/pageScroller";

const PREFIX = "kb:scroll:";
// The slot of a page's own scrolling element (`inner` below). Not the page's
// slot: one URL scrolls the page on a phone and the element on a desktop.
const INNER_PREFIX = "kb:scroll-in:";
// Bound the post-mount restore retry so it can NEVER become an idle loop
// (architecture invariant §2 in spirit): once the document is tall enough we
// restore and stop; if the content never grows we give up after ~1s of frames.
const MAX_RESTORE_FRAMES = 60;
const EMPTY_EPHEMERAL: readonly string[] = [];

// W3.D/S2 — the `ephemeralParams` amendment (invariant #31): strip the named
// query params from the STORAGE key only — the URL itself is untouched, and
// the stored offset still restores to whatever the live URL shows. This is
// deliberately NOT a general "ignore these params" escape hatch: the key
// still derives PURELY from the URL (no new component state), it just
// canonicalises a caller-declared set of params that toggle ephemeral UI
// (e.g. one that opens/closes a sheet over the list; no route has one now)
// rather than genuinely re-scoping the scrollable content. Pure + a plain
// string return so the hook below can depend on it as one primitive value
// regardless of whether the caller passes a fresh array literal each render.
export function normalizeScrollKey(
  rawKey: string,
  ephemeralParams: readonly string[],
): string {
  if (ephemeralParams.length === 0) return rawKey;
  const qIdx = rawKey.indexOf("?");
  if (qIdx === -1) return rawKey;
  const path = rawKey.slice(0, qIdx);
  const params = new URLSearchParams(rawKey.slice(qIdx + 1));
  let changed = false;
  for (const p of ephemeralParams) {
    if (params.has(p)) {
      params.delete(p);
      changed = true;
    }
  }
  if (!changed) return rawKey;
  const qs = params.toString();
  return qs ? `${path}?${qs}` : path;
}

interface Scroller {
  target: EventTarget;
  offset(): number;
  room(): number;
  scrollTo(y: number): void;
}

/// `el`, or the window where there is no page scroller (a test without the shell).
function scrollerOf(el: HTMLElement | null): Scroller {
  return el
    ? {
        target: el,
        offset: () => el.scrollTop,
        room: () => el.scrollHeight - el.clientHeight,
        scrollTo: (y) => {
          el.scrollTop = y;
        },
      }
    : {
        target: window,
        offset: () => window.scrollY,
        room: () => document.documentElement.scrollHeight - window.innerHeight,
        scrollTo: (y) => window.scrollTo(0, y),
      };
}

/// Writes the scroller's offset to `slot` when the page goes away. `y` is
/// remembered as it moves: by the time the cleanup runs the element may be gone.
/// `moved` is the `dirty` guard: an offset nobody scrolled to is never stored.
function keepOffset(scroller: Scroller, slot: string, moved: boolean): () => void {
  let y = scroller.offset();
  const onScroll = () => {
    y = scroller.offset();
    moved = true;
  };
  const persist = () => {
    if (moved) sessionStorage.setItem(slot, String(Math.round(y)));
  };
  scroller.target.addEventListener("scroll", onScroll, { passive: true });
  window.addEventListener("pagehide", persist);
  return () => {
    scroller.target.removeEventListener("scroll", onScroll);
    window.removeEventListener("pagehide", persist);
    persist();
  };
}

/// Drop the page's kept place for this key: a caller that is about to put the
/// reader somewhere itself (a board opened at a post). Call it from an effect
/// declared BEFORE `useScrollRestoration`.
export function forgetScroll(key: string, ephemeralParams: readonly string[] = EMPTY_EPHEMERAL): void {
  sessionStorage.removeItem(PREFIX + normalizeScrollKey(key, ephemeralParams));
}

// Per-tab scroll restoration keyed on the full URL (path + query). A page
// scrolls as a whole, in the shell's `.view` (lib/pageScroller.ts), so a single
// offset is the whole story. We:
//   • track the live offset in a passive `scroll` listener (it only wakes while
//     the user scrolls — no standing timer),
//   • persist it on unmount + `pagehide` (return-from-detail / hard reload),
//   • restore it when the same URL re-mounts, retrying per-frame until the
//     virtualizer/list has laid out enough height to actually reach the target.
// sessionStorage (not localStorage) so two tabs on different views never fight
// and the slot clears when the tab closes.
//
// The `dirty` guard is load-bearing: if the user navigates away *before* the
// restore lands (no scroll happened), we must NOT overwrite the saved slot with
// the current 0 — only persist once a real (or restored) scroll has occurred.
//
// `ephemeralParams` (W3.D/S2, optional, default none — every pre-W3 call site
// is unaffected): params in this list are stripped from the KEY only (see
// `normalizeScrollKey`), so a param that toggles ephemeral UI on top of a
// stable scrollable view (e.g. one that opens a bottom sheet) doesn't fragment one scroll position into N slots.
//
// `inner` (optional): an element of the page that scrolls INSTEAD of the page
// in a wide window (/review-notes). Its offset is kept beside the
// page's. `ready` says its rows are drawn: until then it is too short to reach
// the stored offset, and what it reports must not be stored either.
export function useScrollRestoration(
  key: string,
  ephemeralParams: readonly string[] = EMPTY_EPHEMERAL,
  inner?: { ref: RefObject<HTMLElement | null>; ready: boolean },
) {
  const normalizedKey = normalizeScrollKey(key, ephemeralParams);

  useEffect(() => {
    const slot = PREFIX + normalizedKey;
    const page = scrollerOf(pageScroller());

    let raf = 0;
    const target = Number(sessionStorage.getItem(slot));
    if (Number.isFinite(target) && target > 0) {
      let frames = 0;
      const tryRestore = () => {
        if (page.room() >= target || frames++ >= MAX_RESTORE_FRAMES) {
          page.scrollTo(target); // fires `scroll` → flips dirty
        } else {
          raf = requestAnimationFrame(tryRestore);
        }
      };
      raf = requestAnimationFrame(tryRestore);
    }

    const release = keepOffset(page, slot, false);
    return () => {
      cancelAnimationFrame(raf);
      release();
    };
    // `normalizedKey` (a plain string) is the correct dependency — it already
    // reflects both `key` and the CONTENTS of `ephemeralParams`, so a caller
    // passing a fresh array literal each render doesn't retrigger this effect
    // unless the normalized key actually changed.
  }, [normalizedKey]);

  const innerRef = inner?.ref;
  const innerReady = inner?.ready ?? false;
  useLayoutEffect(() => {
    const el = innerRef?.current;
    if (!el || !innerReady) return;
    const slot = INNER_PREFIX + normalizedKey;
    const saved = Number(sessionStorage.getItem(slot));
    if (saved > 0 && el.scrollTop === 0) el.scrollTop = saved;
    // A place kept across a change of filter counts as scrolled to.
    return keepOffset(scrollerOf(el), slot, el.scrollTop > 0);
  }, [innerRef, innerReady, normalizedKey]);
}
