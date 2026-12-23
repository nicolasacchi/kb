// PH2-0A - is the soft keyboard up? The shared version of the terminal's probe, with its OWN visual-viewport
// baseline (a second map; nothing is shared with the terminal's module).
//
// There is no keyboard event on the web, so the signal is the visual viewport being at least
// KB_MIN_DELTA_PX shorter than the tallest viewport seen on this page at the same layout WIDTH (rotating changes
// the width; the keyboard never does), while an editable element has focus and the page is not pinch-zoomed
// (zoom also shrinks the visual viewport). NEVER a raw `visualViewport.height < N` test: that fires on a small
// window or a landscape phone with no keyboard at all. The baseline covers browsers that shrink the layout
// viewport too (innerHeight falls with the keyboard).
// A fine-pointer device (a desktop or tablet window being dragged shorter at the same width, which shrinks the
// visual viewport exactly like a keyboard) never reports open: the signal is gated on `(pointer: coarse)` when
// `matchMedia` exists. This is a heuristic, not a guarantee, on a coarse-pointer device with a hardware keyboard.
// UNVERIFIED on hardware: the real Android numbers; tests model the keyboard with a mocked visualViewport.

import { useEffect, useState, type RefObject } from "react";

/** The visual viewport must be at least this many CSS px below the baseline (a URL-bar collapse is ~56). */
export const KB_MIN_DELTA_PX = 120;
/** Above this scale the shrink is a pinch zoom, not a keyboard. */
const MAX_SCALE = 1.05;

/** Tallest viewport height seen per layout width (CSS px, rounded). */
const baseline = new Map<number, number>();

const widthKey = (w: Window): number => Math.round(w.innerWidth);
const visibleHeight = (w: Window): number => w.visualViewport?.height ?? w.innerHeight;

/** Remember the tallest viewport at this layout width (call while the keyboard is down, and on resize). */
export function sampleKeyboardBaseline(w: Window = window): void {
  const k = widthKey(w);
  // The baseline only ever rises: a sample taken while the keyboard is up is simply below it.
  baseline.set(k, Math.max(baseline.get(k) ?? 0, w.innerHeight, visibleHeight(w)));
  // A desktop window being dragged makes many widths: keep the map small (the live width is re-sampled at once).
  if (baseline.size > 8) {
    const keep = baseline.get(k) ?? 0;
    baseline.clear();
    baseline.set(k, keep);
  }
}

function editableFocused(w: Window): boolean {
  const el = w.document.activeElement;
  if (!(el instanceof HTMLElement)) return false;
  return el.tagName === "TEXTAREA" || el.tagName === "INPUT" || el.isContentEditable === true;
}

/** The visual viewport is short by at least a keyboard's height, wherever the focus is. */
function viewportShort(w: Window): boolean {
  const vv = w.visualViewport;
  if (!vv) return false;
  sampleKeyboardBaseline(w);
  if (vv.scale > MAX_SCALE) return false;
  if (typeof w.matchMedia === "function" && !w.matchMedia("(pointer: coarse)").matches) return false;
  const base = baseline.get(widthKey(w)) ?? 0;
  return base - vv.height >= KB_MIN_DELTA_PX;
}

export function keyboardOpen(w: Window = window): boolean {
  return viewportShort(w) && editableFocused(w);
}

export function resetKeyboardBaselineForTests(): void {
  baseline.clear();
}

/** Call `read` now and whenever `keyboardOpen()` may have changed: when the visual viewport resizes or scrolls
 *  and when focus moves in or out of an editable element. Returns the way to stop. */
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

/** A reactive view of `keyboardOpen()`. */
export function useKeyboardOpen(): boolean {
  const [open, setOpen] = useState<boolean>(() => (typeof window === "undefined" ? false : keyboardOpen()));
  useEffect(() => watchKeyboard(() => setOpen(keyboardOpen())), []);
  return open;
}

/**
 * For a fixed layer that must stay inside the visual viewport. While the soft keyboard is up `layer` carries
 * `--kb-term-vvh` (the visual viewport's height), `--kb-term-vvt` (its top in the layout viewport) and the empty
 * attribute `data-kb-keyboard`. Without a keyboard it has none of them, so the layer's CSS fallbacks are its
 * plain place. A press on a button takes the focus from the field before the keyboard goes: the layer keeps its
 * place until the viewport grows back, or the button would move away under the finger and miss its click.
 */
export function useKeyboardInset(layer: RefObject<HTMLElement | null>, enabled: boolean): void {
  useEffect(() => {
    const el = layer.current;
    if (!enabled || !el) return;
    const clear = (): void => {
      el.style.removeProperty("--kb-term-vvh");
      el.style.removeProperty("--kb-term-vvt");
      el.removeAttribute("data-kb-keyboard");
    };
    const stop = watchKeyboard(() => {
      const vv = window.visualViewport;
      const up = el.hasAttribute("data-kb-keyboard") ? viewportShort(window) : keyboardOpen();
      if (!vv || !up) return clear();
      el.style.setProperty("--kb-term-vvh", `${Math.round(vv.height)}px`);
      el.style.setProperty("--kb-term-vvt", `${Math.round(vv.offsetTop)}px`);
      el.setAttribute("data-kb-keyboard", "");
    });
    return () => {
      stop();
      clear();
    };
  }, [layer, enabled]);
}
