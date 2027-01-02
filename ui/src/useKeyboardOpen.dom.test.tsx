// @vitest-environment jsdom
import { act, createElement, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { KB_MIN_DELTA_PX, keyboardOpen, resetKeyboardBaselineForTests, useKeyboardInset, useKeyboardOpen } from "./useKeyboardOpen";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// A visual viewport double: its box, a scale and the events the hooks listen to.
class FakeVV extends EventTarget {
  height = 700;
  offsetTop = 0;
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
  // A finger: jsdom has a matchMedia of its own since 31.1, and it answers for a mouse.
  Object.defineProperty(window, "matchMedia", { configurable: true, value: (q: string) => ({ matches: q === "(pointer: coarse)" }) });
  input = document.createElement("input");
  document.body.appendChild(input);
});
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  input.remove();
  root = host = null;
  Reflect.deleteProperty(window, "visualViewport");
  Reflect.deleteProperty(window, "matchMedia");
});

const resize = (h: number) =>
  act(() => {
    vv.height = h;
    vv.dispatchEvent(new Event("resize"));
  });

describe("useKeyboardInset", () => {
  function Layer({ enabled }: { enabled: boolean }) {
    const ref = useRef<HTMLDivElement | null>(null);
    useKeyboardInset(ref, enabled);
    return createElement("div", { id: "layer", ref });
  }
  const show = (enabled = true): void => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root!.render(createElement(Layer, { enabled })));
  };
  /** The two variables, then whether the keyboard attribute is there. */
  const inset = (): (string | boolean)[] => {
    const el = host!.querySelector<HTMLElement>("#layer")!;
    return [el.style.getPropertyValue("--kb-term-vvh"), el.style.getPropertyValue("--kb-term-vvt"), el.hasAttribute("data-kb-keyboard")];
  };
  const NONE = ["", "", false];

  it("sets nothing without a keyboard: a URL bar's change and a pinch zoom move no layer", () => {
    input.focus();
    show();
    expect(inset()).toEqual(NONE);
    resize(644.4);
    expect(inset()).toEqual(NONE);
    vv.scale = 2;
    resize(350);
    expect(inset()).toEqual(NONE);
  });

  it("follows the visual viewport while the keyboard is up, its pan too, and lets go when the keyboard does", () => {
    input.focus();
    show();
    resize(400);
    expect(inset()).toEqual(["400px", "0px", true]);
    vv.offsetTop = 90;
    act(() => void vv.dispatchEvent(new Event("scroll")));
    expect(inset()).toEqual(["400px", "90px", true]);
    act(() => input.blur());
    resize(700);
    expect(inset()).toEqual(NONE);
  });

  it("a press on a button in the layer takes the focus, and the layer stays until the viewport grows back", () => {
    show();
    const layer = host!.querySelector<HTMLElement>("#layer")!;
    const field = layer.appendChild(document.createElement("input"));
    const button = layer.appendChild(document.createElement("button"));
    act(() => field.focus());
    resize(400);
    act(() => {
      button.dispatchEvent(new Event("pointerdown", { bubbles: true }));
      field.blur();
    });
    expect(document.activeElement).not.toBe(field);
    expect(inset()).toEqual(["400px", "0px", true]);
    resize(420);
    expect(inset()).toEqual(["420px", "0px", true]);
    resize(700);
    expect(inset()).toEqual(NONE);
    // The focus gone, a short viewport alone is no keyboard.
    resize(400);
    expect(inset()).toEqual(NONE);
  });

  it("a pinch zoom while the keyboard is up lets go of the layer", () => {
    input.focus();
    show();
    resize(400);
    vv.scale = 2;
    resize(350);
    expect(inset()).toEqual(NONE);
  });

  it("marks the layer with an empty data-kb-keyboard exactly while the keyboard is up", () => {
    input.focus();
    show();
    const layer = host!.querySelector("#layer")!;
    resize(400);
    expect(layer.getAttribute("data-kb-keyboard")).toBe("");
    resize(700);
    expect(layer.getAttribute("data-kb-keyboard")).toBeNull();
  });

  it("does nothing while disabled (a desktop layout)", () => {
    input.focus();
    show(false);
    resize(400);
    expect(inset()).toEqual(NONE);
  });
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
