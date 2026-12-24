// HUBSWITCH — the mini rail's scrolling. Its scrollbar is hidden (it would
// squeeze a 44 px column), so two things stand in for it:
//
// - `edges`: which edges have more marks beyond them, as React state, so the
//   rail can fade the edge that continues. State moves only when an edge
//   flips, so scrolling does not re-render.
// - the open terminal's mark is kept in sight: when the rail mounts, when the
//   open terminal changes, and while the rail's layout is still settling (the
//   rows arrive, the needs count appears, the window resizes). Once the reader
//   scrolls the rail themselves (`release`), it stays where they put it until
//   the open terminal changes. Only the rail scrolls, never the page, and the
//   mark lands clear of the fades.
//
// Scroll, window resize and box resize are coalesced to one animation frame.

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { RAIL_FADE_PX, nearestScrollDelta, scrollEdges } from "./railModel";

export interface ScrollEdges {
  top: boolean;
  bottom: boolean;
}

const NONE: ScrollEdges = { top: false, bottom: false };

/**
 * `content` is any value that changes when the rail's marks do (the grouped rows). `release` is for the
 * reader's own scrolling: a wheel, a touch drag, a focus move with the arrow keys.
 */
export function useRailScroll(
  ref: RefObject<HTMLElement | null>,
  currentId: string | null,
  content: unknown,
): { edges: ScrollEdges; release: () => void } {
  const [edges, setEdges] = useState<ScrollEdges>(NONE);
  const follow = useRef<{ id: string | null; on: boolean }>({ id: currentId, on: true });

  const measure = useCallback(() => {
    const el = ref.current;
    if (el === null) return;
    const next = scrollEdges(el.scrollTop, el.clientHeight, el.scrollHeight);
    setEdges((prev) => (prev.top === next.top && prev.bottom === next.bottom ? prev : next));
  }, [ref]);

  const reveal = useCallback(() => {
    const box = ref.current;
    if (box === null || !follow.current.on) return;
    const open = box.querySelector<HTMLElement>('[aria-current="page"]');
    if (open === null) return;
    const view = box.getBoundingClientRect();
    if (view.bottom <= view.top) return; // not laid out: nothing to bring into view
    const item = open.getBoundingClientRect();
    const delta = nearestScrollDelta(view.top, view.bottom, item.top, item.bottom, RAIL_FADE_PX);
    if (delta !== 0) box.scrollTop += delta;
  }, [ref]);

  const release = useCallback(() => {
    follow.current.on = false;
  }, []);

  useLayoutEffect(() => {
    if (follow.current.id !== currentId) follow.current = { id: currentId, on: true };
    reveal();
    measure();
  }, [reveal, measure, currentId, content]);

  useEffect(() => {
    const el = ref.current;
    if (el === null) return;
    let frame = 0;
    let resized = false;
    const schedule = (): void => {
      if (frame !== 0) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        if (resized) reveal();
        resized = false;
        measure();
      });
    };
    const onResize = (): void => {
      resized = true;
      schedule();
    };
    el.addEventListener("scroll", schedule, { passive: true });
    window.addEventListener("resize", onResize);
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(onResize);
    observer?.observe(el);
    return () => {
      el.removeEventListener("scroll", schedule);
      window.removeEventListener("resize", onResize);
      observer?.disconnect();
      if (frame !== 0) cancelAnimationFrame(frame);
    };
  }, [ref, reveal, measure]);

  return { edges, release };
}
