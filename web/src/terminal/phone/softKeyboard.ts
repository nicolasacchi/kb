// The soft keyboard and the focus are two things: the system's Back button, another tab and another app close the
// keyboard and leave the field `document.activeElement`. A script that focuses such a field changes nothing, and
// whether the keyboard comes back is then the browser's choice. Here it always does, and a keyboard that is up is
// left alone.

import { keyboardOpen } from "./keyboardOpen";

/** The keyboard takes this long to come up: until then the viewport does not show it, and a second tap leaves it be. */
export const KB_RISE_MS = 700;

const askedAt = new WeakMap<HTMLElement, number>();

function matches(query: string, without: boolean): boolean {
  return typeof window.matchMedia === "function" ? window.matchMedia(query).matches : without;
}

/**
 * Focus `el` so that its soft keyboard shows. Call it inside the gesture: iOS grants a keyboard to nothing else.
 * A field that has the focus while the keyboard is down loses it first. Blur ends a composition as any blur does,
 * and its text is kept by `compositionend`.
 */
export function focusForTyping(el: HTMLElement, options?: FocusOptions): void {
  const now = performance.now();
  if (document.activeElement === el) {
    // The wait counts from the last time the keyboard was asked for, not from a tap that found it up.
    if (now - (askedAt.get(el) ?? -Infinity) < KB_RISE_MS || !matches("(pointer: coarse)", true) || keyboardOpen()) return;
    el.blur();
  }
  askedAt.set(el, now);
  el.focus(options);
}

/**
 * Let go of the field when the page goes out of sight, so that nothing is left over that has the focus and no
 * keyboard. Only where fingers do everything: with a mouse or a trackpad there is a real keyboard too, and its
 * reader types on after coming back. Returns the way to stop.
 */
export function releaseWhenHidden(field: () => HTMLElement | null): () => void {
  const onVisibility = (): void => {
    if (document.visibilityState !== "hidden") return;
    const el = field();
    if (el === null || document.activeElement !== el) return;
    if (!matches("(pointer: coarse)", false) || matches("(any-pointer: fine)", false)) return;
    askedAt.delete(el);
    el.blur();
  };
  document.addEventListener("visibilitychange", onVisibility);
  return () => document.removeEventListener("visibilitychange", onVisibility);
}
