// @vitest-environment jsdom
// CVTYPE - the soft-keyboard probe: a shorter visual viewport at the SAME layout width, an editable focused,
// no pinch zoom. Rotating (a new width) and an emulated keyboard that changes `screen.*` must not fool it.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { keyboardOpen, KB_MIN_DELTA_PX, resetKeyboardBaselineForTests, sampleKeyboardBaseline } from "./keyboardOpen";

function win(o: { w: number; h: number; vv: number; scale?: number; screen?: [number, number]; focus?: boolean }): Window {
  const ta = document.createElement("textarea");
  document.body.appendChild(ta);
  if (o.focus) ta.focus();
  else (document.activeElement as HTMLElement | null)?.blur();
  return {
    innerWidth: o.w,
    innerHeight: o.h,
    visualViewport: { height: o.vv, scale: o.scale ?? 1 },
    screen: { width: o.screen?.[0] ?? 390, height: o.screen?.[1] ?? 844 },
    document,
  } as unknown as Window;
}

beforeEach(() => resetKeyboardBaselineForTests());
afterEach(() => document.body.replaceChildren());

describe("keyboardOpen", () => {
  it("is false with nothing shrunk", () => {
    const w = win({ w: 390, h: 844, vv: 844, focus: true });
    sampleKeyboardBaseline(w);
    expect(keyboardOpen(w)).toBe(false);
  });
  it("is true when the visual viewport is KB_MIN_DELTA_PX below the baseline and an editable is focused", () => {
    sampleKeyboardBaseline(win({ w: 390, h: 844, vv: 844 }));
    expect(keyboardOpen(win({ w: 390, h: 844, vv: 844 - KB_MIN_DELTA_PX, focus: true }))).toBe(true);
    expect(keyboardOpen(win({ w: 390, h: 844, vv: 844 - KB_MIN_DELTA_PX + 1, focus: true }))).toBe(false);
  });
  it("a layout viewport that shrinks too (a resizing browser) still counts, and screen.* is ignored", () => {
    sampleKeyboardBaseline(win({ w: 390, h: 844, vv: 844, screen: [1920, 1080] }));
    expect(keyboardOpen(win({ w: 390, h: 400, vv: 400, screen: [390, 844], focus: true }))).toBe(true);
  });
  it("needs a focused editable", () => {
    sampleKeyboardBaseline(win({ w: 390, h: 844, vv: 844 }));
    expect(keyboardOpen(win({ w: 390, h: 844, vv: 400, focus: false }))).toBe(false);
  });
  it("a pinch zoom is not the keyboard", () => {
    sampleKeyboardBaseline(win({ w: 390, h: 844, vv: 844 }));
    expect(keyboardOpen(win({ w: 390, h: 844, vv: 400, scale: 2, focus: true }))).toBe(false);
  });
  it("a rotation (another width) has no baseline yet and is not the keyboard", () => {
    sampleKeyboardBaseline(win({ w: 390, h: 844, vv: 844 }));
    expect(keyboardOpen(win({ w: 844, h: 390, vv: 390, focus: true }))).toBe(false);
  });
  it("no visual viewport API: false", () => {
    const w = { ...win({ w: 390, h: 844, vv: 844 }), visualViewport: null } as unknown as Window;
    expect(keyboardOpen(w)).toBe(false);
  });
});
