// FUTERMFULL — full screen as what stands in a pane sees it: the terminal, the conversation in its place, the
// card of a terminal that ended, the phone's sheet. The state is the page's (`pageFullscreen.ts`), so none of
// them ends it by going away.
//
// A panel with no terminal page around it is the exception: the state is its own, it wears the cover itself
// (`ownCover`), the page behind it is inert meanwhile, and full screen ends when it goes.

import { useCallback, useContext, useEffect, useLayoutEffect, useRef } from "react";
import { coverPage } from "./coverPage";
import {
  FULLSCREEN_KEYS,
  FramedContext,
  WHOLE_FULLSCREEN_KEYS,
  exitPageFullscreen,
  pageFullscreen,
  togglePageFullscreen,
  toggleWholeFullscreen,
  useNoCoverOnPhone,
  usePageFullscreen,
  wholeFullscreenAvailable,
} from "./pageFullscreen";
import { useIsActivePane } from "./split/paneContext";

/** How long a tap waits for the browser to enter full screen before saying it did not. */
export const FULLSCREEN_GRACE_MS = 1500;
export const FULLSCREEN_FAILED = "Full screen is not available here.";

export interface UseFullscreen {
  /** This one is full screen. */
  on: boolean;
  /** `on`, once the browser has answered: the box of now is the one to fit. */
  settled: boolean;
  /** The page is full screen, whichever of its terminals covers it. */
  pageOn: boolean;
  /** The other terminal of the page covers this one. */
  covered: boolean;
  /** This panel wears the cover: there is no frame around it. */
  ownCover: boolean;
  /** The key that does the same, where there is one. */
  keys: string | undefined;
  toggle: () => void;
  exit: () => void;
  /** The whole page with its side panels; null where there is none (the phone, a panel on its own, a browser that cannot). */
  whole: WholeFullscreen | null;
}

export interface WholeFullscreen {
  /** The page is full screen and no terminal covers it. */
  on: boolean;
  keys: string;
  toggle: () => void;
}

/** `el`: the panel element, for one that may have to be its own cover. `phone`: the phone layout. */
export function useFullscreen(el: HTMLElement | null, phone: boolean): UseFullscreen {
  const page = usePageFullscreen();
  const framed = useContext(FramedContext);
  const active = useIsActivePane();
  const me = useRef<object>({}).current;
  const by = framed ? null : me;
  const pageOn = page.holder === by && (phone ? page.native : page.on);
  const on = pageOn && active;
  const ownCover = on && !framed && !phone;
  useNoCoverOnPhone(phone && !framed);
  useLayoutEffect(() => {
    if (ownCover && el) return coverPage(el);
  }, [ownCover, el]);
  useEffect(
    () => () => {
      if (pageFullscreen().holder === me) exitPageFullscreen();
    },
    [me],
  );
  const toggle = useCallback((): void => togglePageFullscreen(phone, by), [phone, by]);
  const exit = useCallback((): void => {
    if (pageFullscreen().holder === by) exitPageFullscreen();
  }, [by]);
  return {
    on,
    settled: on && !page.entering,
    pageOn,
    covered: pageOn && !active,
    ownCover,
    keys: framed && !phone ? FULLSCREEN_KEYS : undefined,
    toggle,
    exit,
    whole:
      framed && !phone && wholeFullscreenAvailable()
        ? { on: page.whole && !page.on, keys: WHOLE_FULLSCREEN_KEYS, toggle: toggleWholeFullscreen }
        : null,
  };
}

const NO_WHOLE = { on: false, toggle: (): void => undefined };

/** `useToggleOrSay` for the whole page's row of More. */
export function useToggleWholeOrSay(fs: UseFullscreen, failed: () => void): () => void {
  return useToggleOrSay(fs.whole ?? NO_WHOLE, failed);
}

/** Where a browser that refuses changes nothing at all (the phone, the whole page), `failed` runs after a short grace. */
export function useToggleOrSay(fs: Pick<UseFullscreen, "on" | "toggle">, failed: () => void): () => void {
  const latest = useRef({ on: fs.on, failed });
  latest.current = { on: fs.on, failed };
  const timer = useRef<number | null>(null);
  const stop = (): void => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
  };
  useEffect(() => stop, []);
  return () => {
    const entering = !fs.on;
    stop();
    fs.toggle();
    if (!entering) return;
    timer.current = window.setTimeout(() => {
      timer.current = null;
      if (!latest.current.on) latest.current.failed();
    }, FULLSCREEN_GRACE_MS);
  };
}
