// "Hide bar": in full screen on the computer the title bar is out of the way and the terminal has its room, until
// the reader asks for the bar. Off at first, remembered in this browser.
//
// The bar is not unmounted and not `display: none`: it stands outside the window's edge and can take the focus,
// so F6 finds it as always. It comes OVER the text, so showing it never changes the terminal's box; the grid is
// fitted once when the setting itself is changed (`GridControls.tsx`).
//
// What brings the bar: the pointer at the window's top edge, the keyboard in it, an open Find, an open menu of
// it. It goes BAR_HIDE_MS after the last of them has ended. A pointer that reaches the edge with a button down
// is selecting text or dragging in a program: it asks for nothing until it has left the edge.

import { useLayoutEffect, useRef, useState, useSyncExternalStore, type RefObject } from "react";
import { onPageFullscreen, pageFullscreen } from "./pageFullscreen";

export const HIDE_BAR_KEY = "kb-term-hide-bar";
/** The bar stays this long (ms) after the pointer, the focus and every menu have left it. */
export const BAR_HIDE_MS = 350;
/** The same when the pointer left the WINDOW: past the edge it is easily overshot, and it comes back. */
export const BAR_HIDE_OUT_MS = 1200;
/** How long (ms) the hint stays that says where the bar is and how to leave. */
export const BAR_HINT_MS = 6000;

function storage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

function readStored(): boolean {
  try {
    return storage()?.getItem(HIDE_BAR_KEY) === "1";
  } catch {
    return false;
  }
}

/**
 * What this window goes by; null until it is first asked. Another window's change is not followed: the setting
 * changes the grid, and only what the reader does in this window may.
 */
let now: boolean | null = null;
const subs = new Set<() => void>();
/** The hint was given since full screen began: another terminal shown in it does not give it again. */
let hinted = false;

export function getHideBar(): boolean {
  now ??= readStored();
  return now;
}

export function setHideBar(on: boolean): void {
  now = on;
  hinted = false;
  try {
    if (on) storage()?.setItem(HIDE_BAR_KEY, "1");
    else storage()?.removeItem(HIDE_BAR_KEY);
  } catch {
    // Private mode: it holds for as long as the page.
  }
  for (const s of [...subs]) s();
}

function subscribe(cb: () => void): () => void {
  subs.add(cb);
  return () => {
    subs.delete(cb);
  };
}

export function useHideBar(): boolean {
  return useSyncExternalStore(subscribe, getHideBar, () => false);
}

onPageFullscreen(() => {
  if (!pageFullscreen().on) hinted = false;
});

/** Whether the hint is due now: once for each time full screen begins with the bar hidden, and when it is hidden. */
export function takeBarHint(): boolean {
  if (hinted) return false;
  hinted = true;
  return true;
}

/** Test seam. */
export function resetHideBarForTest(): void {
  now = null;
  hinted = false;
}

/** The words of the hint. `keys`: the key that leaves full screen, where there is one. */
export function barHint(keys: string | undefined): string {
  return `The bar is hidden. Move the pointer to the top edge or press F6 to see it. ${keys ? `${keys} leaves full screen.` : "Its Exit button leaves full screen."}`;
}

/** A menu or list of the bar that is open. */
const OPEN = '[aria-haspopup][aria-expanded="true"]';

/**
 * Whether a hidden bar is over the text now. `bar` is the title bar, `edge` the strip along the window's top
 * edge. `on`: the bar is hidden. `held`: it has to show, whatever the pointer does (Find is open).
 */
export function useBarPeek(bar: RefObject<HTMLElement | null>, edge: RefObject<HTMLElement | null>, on: boolean, held: boolean): boolean {
  const [shown, setShown] = useState(false);
  const holds = useRef(held);
  holds.current = held;
  const settle = useRef<(() => void) | null>(null);

  useLayoutEffect(() => {
    const el = bar.current;
    if (!on || el === null) return;
    let over = false;
    let dragged = false;
    let up = false;
    let timer: number | null = null;
    const show = (next: boolean): void => {
      up = next;
      setShown(next);
    };
    const wanted = (): boolean => over || holds.current || el.contains(document.activeElement) || el.querySelector(OPEN) !== null;
    const stop = (): void => {
      if (timer !== null) window.clearTimeout(timer);
      timer = null;
    };
    const look = (delay = BAR_HIDE_MS): void => {
      if (wanted()) {
        stop();
        if (!up) show(true);
        return;
      }
      if (!up) return;
      stop();
      // Looked at again then: in between the focus may have moved within the bar, by way of nowhere.
      timer = window.setTimeout(() => {
        timer = null;
        if (!wanted()) show(false);
      }, delay);
    };
    settle.current = look;
    show(wanted());

    const onOver = (e: PointerEvent): void => {
      const at = e.target instanceof Node ? e.target : null;
      const was = over;
      if (edge.current?.contains(at) === true) {
        if (e.buttons !== 0) dragged = true;
        over = !dragged;
      } else {
        dragged = false;
        // A drag that comes onto a bar that is about to go does not keep it; one that began in it does.
        over = el.contains(at) && (was || e.buttons === 0);
      }
      if (over || was) look();
    };
    const onOut = (e: PointerEvent): void => {
      if (e.relatedTarget !== null) return;
      dragged = false;
      if (!over) return;
      over = false;
      look(BAR_HIDE_OUT_MS);
    };
    const onFocus = (): void => look();
    document.addEventListener("pointerover", onOver, true);
    document.addEventListener("pointerout", onOut, true);
    el.addEventListener("focusin", onFocus);
    el.addEventListener("focusout", onFocus);
    // A menu opens and closes without the pointer or the focus having to move.
    const menus = new MutationObserver(() => look());
    menus.observe(el, { subtree: true, childList: true, attributes: true, attributeFilter: ["aria-expanded"] });
    return () => {
      stop();
      settle.current = null;
      document.removeEventListener("pointerover", onOver, true);
      document.removeEventListener("pointerout", onOut, true);
      el.removeEventListener("focusin", onFocus);
      el.removeEventListener("focusout", onFocus);
      menus.disconnect();
      setShown(false);
    };
  }, [bar, edge, on]);

  useLayoutEffect(() => settle.current?.(), [held]);

  return on && shown;
}
