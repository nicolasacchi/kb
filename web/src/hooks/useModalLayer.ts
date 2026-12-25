import { useEffect, useRef, type RefObject } from "react";

// What a layer over the page owes the keyboard: the page behind it cannot be reached (`inert`), and closing it gives
// the focus back to what opened it. For layers that render inside the app shell (`.app`); a native `<dialog>` and the
// shared Sheet do this themselves. The toasts stay reachable: they are messages, drawn above every layer.

const LIVE = ".kb-toasts";

/** `layer` is any element of the layer, mounted for as long as the layer is open. */
export function useModalLayer(layer: RefObject<HTMLElement | null>): void {
  const opener = useRef<Element | null>(null);
  if (opener.current === null && typeof document !== "undefined") opener.current = document.activeElement;

  useEffect(() => {
    const own = layer.current;
    const shell = own?.closest(".app");
    if (!own || !shell) return;
    const from = window.location.href;
    const back = opener.current;
    const behind = [...shell.children].filter((el) => !el.contains(own) && !el.matches(LIVE) && !el.hasAttribute("inert"));
    for (const el of behind) el.setAttribute("inert", "");
    return () => {
      for (const el of behind) el.removeAttribute("inert");
      // A layer that led to another page has nothing to go back to.
      if (window.location.href !== from) return;
      const held = document.activeElement;
      if (held && held !== document.body && !own.contains(held)) return;
      if (back instanceof HTMLElement && back.isConnected && back !== document.body) back.focus();
    };
  }, [layer]);
}
