// A finger's screen with a soft keyboard, for jsdom: the visual viewport that the keyboard shortens, and the pointer.

import { vi } from "vitest";
import { resetKeyboardBaselineForTests, sampleKeyboardBaseline } from "./keyboardOpen";

/** `keyboard(true)` puts it up. `mouse`: the screen has a mouse or a trackpad too. Undone by `undo`. */
export function fakeTouchScreen({ mouse = false } = {}): { keyboard(up: boolean): void; undo(): void } {
  const vv = Object.assign(new EventTarget(), { height: 800, offsetTop: 0, scale: 1 });
  const before = Object.getOwnPropertyDescriptor(window, "visualViewport");
  const inner = Object.getOwnPropertyDescriptor(window, "innerHeight");
  Object.defineProperty(window, "visualViewport", { configurable: true, value: vv });
  Object.defineProperty(window, "innerHeight", { configurable: true, value: 800 });
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: q === "(pointer: coarse)" || (mouse && q === "(any-pointer: fine)"), addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }));
  resetKeyboardBaselineForTests();
  sampleKeyboardBaseline();
  return {
    keyboard: (up) => {
      vv.height = up ? 500 : 800;
      vv.dispatchEvent(new Event("resize"));
    },
    undo: () => {
      vi.unstubAllGlobals();
      if (before) Object.defineProperty(window, "visualViewport", before);
      else delete (window as { visualViewport?: unknown }).visualViewport;
      if (inner) Object.defineProperty(window, "innerHeight", inner);
      resetKeyboardBaselineForTests();
    },
  };
}

/** The page goes out of sight, or comes back. */
export function pageIs(state: "hidden" | "visible"): void {
  Object.defineProperty(document, "visibilityState", { configurable: true, value: state });
  document.dispatchEvent(new Event("visibilitychange"));
  delete (document as { visibilityState?: unknown }).visibilityState;
}

/** The focus events of `el` from now on, as "blur" and "focus". */
export function focusLog(el: HTMLElement): string[] {
  const log: string[] = [];
  for (const t of ["blur", "focus"]) el.addEventListener(t, () => log.push(t));
  return log;
}
