// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { KB_MIN_DELTA_PX, keyboardOpen, resetKeyboardBaselineForTests, useKeyboardOpen } from "./useKeyboardOpen";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// A visual viewport double: a height, a scale and the resize event the hook listens to.
class FakeVV extends EventTarget {
  height = 700;
  scale = 1;
}
let vv: FakeVV;
let root: Root | null = null;
let host: HTMLElement | null = null;
let input: HTMLInputElement;

beforeEach(() => {
  resetKeyboardBaselineForTests();
  vv = new FakeVV();
  Object.defineProperty(window, "visualViewport", { value: vv, configurable: true });
  Object.defineProperty(window, "innerHeight", { value: 700, configurable: true });
  input = document.createElement("input");
  document.body.appendChild(input);
});
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  input.remove();
  root = host = null;
  Reflect.deleteProperty(window, "visualViewport");
});

const resize = (h: number) =>
  act(() => {
    vv.height = h;
    vv.dispatchEvent(new Event("resize"));
  });

describe("ui useKeyboardOpen (PH2-0A)", () => {
  it("is closed with no visual viewport", () => {
    Reflect.deleteProperty(window, "visualViewport");
    expect(keyboardOpen()).toBe(false);
  });

  it("opens only when the viewport shrank by KB_MIN_DELTA_PX or more AND an editable has focus", () => {
    expect(keyboardOpen()).toBe(false); // samples the 700 baseline
    input.focus();
    vv.height = 700 - KB_MIN_DELTA_PX + 1;
    expect(keyboardOpen()).toBe(false);
    vv.height = 700 - KB_MIN_DELTA_PX;
    expect(keyboardOpen()).toBe(true);
    input.blur();
    expect(keyboardOpen()).toBe(false);
  });

  it("never reads a small window as a keyboard: a short viewport with no earlier tall sample stays closed", () => {
    resetKeyboardBaselineForTests();
    Object.defineProperty(window, "innerHeight", { value: 480, configurable: true });
    vv.height = 480;
    input.focus();
    expect(keyboardOpen()).toBe(false);
  });

  it("a pinch zoom is not a keyboard", () => {
    keyboardOpen();
    input.focus();
    vv.height = 400;
    vv.scale = 2;
    expect(keyboardOpen()).toBe(false);
  });

  it("the hook follows visual viewport resizes", () => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    function Probe() {
      return createElement("span", { id: "kb" }, useKeyboardOpen() ? "open" : "closed");
    }
    input.focus();
    act(() => root!.render(createElement(Probe)));
    expect(host.querySelector("#kb")!.textContent).toBe("closed");
    resize(480);
    expect(host.querySelector("#kb")!.textContent).toBe("open");
    resize(700);
    expect(host.querySelector("#kb")!.textContent).toBe("closed");
  });

  it("a fine-pointer window dragged shorter at the same width never reports open", () => {
    Object.defineProperty(window, "matchMedia", { value: () => ({ matches: false }), configurable: true });
    try {
      input.focus();
      expect(keyboardOpen()).toBe(false);
      vv.height = 700 - KB_MIN_DELTA_PX - 40;
      expect(keyboardOpen()).toBe(false);
      Object.defineProperty(window, "matchMedia", { value: () => ({ matches: true }), configurable: true });
      expect(keyboardOpen()).toBe(true);
    } finally {
      Reflect.deleteProperty(window, "matchMedia");
    }
  });
});
