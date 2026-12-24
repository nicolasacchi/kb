// @vitest-environment jsdom
// PHUI-TERM - the reactive soft-keyboard signal: the same `keyboardOpen()` rule, re-read when the visual viewport
// moves or focus changes, never a raw viewport-height test.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { resetKeyboardBaselineForTests } from "./keyboardOpen";
import { useKeyboardOpen } from "./useKeyboardOpen";
import { mount, type Mounted } from "./driveTestkit";

let m: Mounted | null = null;
let vv: { height: number; offsetTop: number; scale: number; listeners: Map<string, Set<() => void>> };

function install(): void {
  vv = { height: 800, offsetTop: 0, scale: 1, listeners: new Map() };
  Object.defineProperty(window, "visualViewport", {
    configurable: true,
    value: {
      get height() {
        return vv.height;
      },
      get offsetTop() {
        return vv.offsetTop;
      },
      get scale() {
        return vv.scale;
      },
      addEventListener: (t: string, cb: () => void) => {
        if (!vv.listeners.has(t)) vv.listeners.set(t, new Set());
        vv.listeners.get(t)!.add(cb);
      },
      removeEventListener: (t: string, cb: () => void) => vv.listeners.get(t)?.delete(cb),
    },
  });
  Object.defineProperty(window, "innerHeight", { configurable: true, value: 800 });
}

function Probe() {
  return <i data-testid="kb">{String(useKeyboardOpen())}</i>;
}
const val = (): string => m!.host.querySelector('[data-testid="kb"]')!.textContent!;
const fire = (type: string): void =>
  act(() => {
    for (const cb of [...(vv.listeners.get(type) ?? [])]) cb();
  });

beforeEach(() => {
  resetKeyboardBaselineForTests();
  install();
});
afterEach(() => {
  m?.unmount();
  m = null;
  document.body.innerHTML = "";
  delete (window as unknown as Record<string, unknown>).visualViewport;
});

describe("useKeyboardOpen", () => {
  it("is false with no keyboard, true once the visual viewport is 120 px short AND an editable has focus", () => {
    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    m = mount(<Probe />);
    expect(val()).toBe("false");
    // Shrunk but nothing editable focused (a collapsing URL bar, say): not a keyboard.
    vv.height = 480;
    fire("resize");
    expect(val()).toBe("false");
    act(() => ta.focus());
    expect(val()).toBe("true");
    act(() => ta.blur());
    expect(val()).toBe("false");
  });

  it("a small shrink and a pinch zoom are not a keyboard", () => {
    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    m = mount(<Probe />);
    act(() => ta.focus());
    vv.height = 700;
    fire("resize");
    expect(val()).toBe("false");
    vv.height = 480;
    vv.scale = 2;
    fire("resize");
    expect(val()).toBe("false");
  });

  it("unmounting removes every listener it added", () => {
    m = mount(<Probe />);
    expect([...vv.listeners.values()].reduce((n, s) => n + s.size, 0)).toBeGreaterThan(0);
    m.unmount();
    m = null;
    expect([...vv.listeners.values()].reduce((n, s) => n + s.size, 0)).toBe(0);
  });
});
