// PHUI-TERM - a reactive view of `keyboardOpen()` (the one soft-keyboard signal, never a raw viewport-height
// test). The probe itself is a plain function; the dock needs to RE-RENDER when it flips, so this hook re-reads
// it when the visual viewport resizes or scrolls and when focus moves in or out of an editable element.

import { useEffect, useState, type RefObject } from "react";
import { keyboardOpen, sampleKeyboardBaseline } from "./keyboardOpen";

/** Call `read` now and whenever `keyboardOpen()` may have changed; returns the way to stop. */
function watchKeyboard(read: () => void): () => void {
  sampleKeyboardBaseline();
  read();
  const vv = window.visualViewport;
  vv?.addEventListener("resize", read);
  vv?.addEventListener("scroll", read);
  window.addEventListener("resize", read);
  document.addEventListener("focusin", read);
  document.addEventListener("focusout", read);
  return () => {
    vv?.removeEventListener("resize", read);
    vv?.removeEventListener("scroll", read);
    window.removeEventListener("resize", read);
    document.removeEventListener("focusin", read);
    document.removeEventListener("focusout", read);
  };
}

export function useKeyboardOpen(): boolean {
  const [open, setOpen] = useState<boolean>(() => (typeof window === "undefined" ? false : keyboardOpen()));
  useEffect(() => watchKeyboard(() => setOpen(keyboardOpen())), []);
  return open;
}

/**
 * For a fixed layer outside the phone's terminal root: while the soft keyboard is up, `--kb-term-vvh` (the
 * visual viewport's height) and `--kb-term-vvt` (its top in the layout viewport) on `layer`. Without a
 * keyboard neither is set, so the layer's CSS fallbacks are its plain place.
 */
export function useKeyboardInset(layer: RefObject<HTMLElement | null>, enabled: boolean): void {
  useEffect(() => {
    const el = layer.current;
    if (!enabled || !el) return;
    const clear = (): void => {
      el.style.removeProperty("--kb-term-vvh");
      el.style.removeProperty("--kb-term-vvt");
    };
    const stop = watchKeyboard(() => {
      const vv = window.visualViewport;
      if (!vv || !keyboardOpen()) return clear();
      el.style.setProperty("--kb-term-vvh", `${Math.round(vv.height)}px`);
      el.style.setProperty("--kb-term-vvt", `${Math.round(vv.offsetTop)}px`);
    });
    return () => {
      stop();
      clear();
    };
  }, [layer, enabled]);
}
