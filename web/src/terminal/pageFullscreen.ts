// Full screen belongs to the terminal PAGE, not to one view of it. It begins with its button, its row of More
// or its key, and it ends with one of those, with the browser's own exit (Esc held, Android's Back), with "Open
// beside", when the last terminal is closed and when the terminal pages are left. Everything else keeps it: the
// conversation in the terminal's place and back, the reader, a dialog, another terminal, a restart, a terminal
// that ended. A reload does not.
//
// The page has a second one, with its side panels and all (`whole`): only the browser's own, begun and ended with
// its row of More or its key. The terminal's can come over it, and gives it back. It ends with the browser's own
// exit, when the last terminal is closed and when the terminal pages are left. Nothing covers anything in it, so
// what asks for `on` need not know of it.
//
// One store for the tab holds the state (`fullscreen.ts` makes it). Who draws it: the ACTIVE pane's frame is the
// cover (`split/SplitPanes.tsx`), and what stands in a pane asks `useFullscreen`. Who ends it: the route
// (`usePageFullscreenOwner`). A panel on another page has no frame around it: it is its own cover and its own
// owner (`useFullscreen.ts`).

import { createContext, useEffect, useLayoutEffect, useSyncExternalStore } from "react";
import { inDialog } from "./barFocus";
import { FS_OFF, createFullscreen, type FsControl, type FsDoc, type FsNav, type FsRoot, type FsState } from "./fullscreen";

export interface PageFullscreen extends FsState {
  /** The panel it belongs to; null for the terminal page's. */
  readonly holder: object | null;
}

const OFF: PageFullscreen = { ...FS_OFF, holder: null };
let page: PageFullscreen = OFF;
let holder: object | null = null;
let control: FsControl | null = null;
const listeners = new Set<() => void>();

const tell = (): void => {
  for (const fn of [...listeners]) fn();
};

function theControl(): FsControl {
  if (control !== null) return control;
  const made = createFullscreen({
    root: document.documentElement as unknown as FsRoot,
    doc: document as unknown as FsDoc,
    nav: navigator as unknown as FsNav,
    // Of a document of its own: a refusal there does not use up the press that this one's request needs.
    probe: document.implementation.createHTMLDocument("").documentElement as unknown as FsRoot,
    onChange: (s) => {
      // Only a test replaces it (below).
      if (control !== made) return;
      page = { ...s, holder };
      tell();
    },
  });
  control = made;
  return made;
}

export function pageFullscreen(): PageFullscreen {
  return page;
}

/** `fn` runs after every change. Returns what ends that. */
export function onPageFullscreen(fn: () => void): () => void {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

export function usePageFullscreen(): PageFullscreen {
  return useSyncExternalStore(onPageFullscreen, pageFullscreen, () => OFF);
}

let canWhole: boolean | null = null;

/** Whether this browser can show the whole page full screen (`toggleWholeFullscreen`). It is asked once. */
export function wholeFullscreenAvailable(): boolean {
  canWhole ??= theControl().canWhole();
  return canWhole;
}

/** The whole page with its side panels, and back. */
export function toggleWholeFullscreen(): void {
  if (!page.on && !page.entering) holder = null;
  theControl().toggleWhole();
}

/** `by`: the panel that is its own cover; the terminal page's without. */
export function togglePageFullscreen(phone: boolean, by: object | null = null): void {
  if (!page.on && !page.entering) holder = by;
  theControl().toggle(phone);
}

/** Off the terminal; a page that was full screen before it still is. */
export function exitPageFullscreen(): void {
  if (page.on || page.entering) void theControl().exit();
}

/** Both of them. */
export function endPageFullscreen(): void {
  if (page.on || page.whole || page.entering) void theControl().end();
}

/** What is inside has the terminal page's frame around it, which is the cover. */
export const FramedContext = createContext(false);

/** The phone layout has no cover: one that a desktop window brought into it (it was narrowed) ends. */
export function useNoCoverOnPhone(phone: boolean): void {
  const { on, native, entering } = usePageFullscreen();
  const stray = phone && on && !native && !entering;
  useLayoutEffect(() => {
    if (stray) exitPageFullscreen();
  }, [stray]);
}

/** The route's side: full screen ends when the route goes, and when it has no terminal to show. */
export function usePageFullscreenOwner(shows: boolean, phone: boolean): void {
  const { on, whole } = usePageFullscreen();
  const lost = (on || whole) && !shows;
  useLayoutEffect(() => {
    if (lost) endPageFullscreen();
  }, [lost]);
  useNoCoverOnPhone(phone);
  useLayoutEffect(() => () => endPageFullscreen(), []);
}

/** As the tooltips and the Icon guide write it. */
export const FULLSCREEN_KEYS = "Shift+F11";
export const WHOLE_FULLSCREEN_KEYS = "Ctrl+Shift+F11";

type Keys = Pick<KeyboardEvent, "key" | "shiftKey" | "ctrlKey" | "altKey" | "metaKey">;

export function isFullscreenKey(e: Keys): boolean {
  return e.key === "F11" && e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey;
}

export function isWholeFullscreenKey(e: Keys): boolean {
  return e.key === "F11" && e.shiftKey && e.ctrlKey && !e.altKey && !e.metaKey;
}

/** The two keys, bound on the window and before the program sees it, like Shift+F6 (`split/useOtherPaneKey.ts`). */
export function useFullscreenKey(on: boolean): void {
  useEffect(() => {
    if (!on) return;
    const onKey = (e: KeyboardEvent): void => {
      const whole = isWholeFullscreenKey(e);
      if ((!whole && !isFullscreenKey(e)) || inDialog(e.target)) return;
      // A browser that cannot do it keeps the key, and so does the program.
      if (whole && !wholeFullscreenAvailable()) return;
      e.preventDefault();
      e.stopPropagation();
      if (e.repeat) return;
      if (whole) toggleWholeFullscreen();
      else togglePageFullscreen(false);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [on]);
}

/** Test seam: full screen is off, whatever the last test left. */
export function __resetPageFullscreen(): void {
  endPageFullscreen();
  control = null;
  canWhole = null;
  holder = null;
  page = OFF;
  tell();
}
