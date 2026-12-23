import { describe, expect, it } from "vitest";
import { FALLBACK_CELL_PX, routeWheel, scrollKey, xtermWheelPx } from "./termWheel";

describe("routeWheel", () => {
  it("converts pixel deltas to whole lines and carries the remainder", () => {
    // 10 px cells: 25 px is two lines with 5 px carried, then 5 more makes the third.
    const a = routeWheel(25, 0, 24, 10, 0);
    expect(a).toEqual({ lines: 2, remainder: 5 });
    const b = routeWheel(5, 0, 24, 10, a.remainder);
    expect(b).toEqual({ lines: 1, remainder: 0 });
  });

  it("scrolls up for a negative delta and drops a stale remainder on a direction flip", () => {
    expect(routeWheel(-30, 0, 24, 10, 0)).toEqual({ lines: -3, remainder: 0 });
    const down = routeWheel(7, 0, 24, 10, 0);
    expect(down).toEqual({ lines: 0, remainder: 7 });
    // The carried +7 must not eat the first line of the upward scroll.
    expect(routeWheel(-12, 0, 24, 10, down.remainder)).toEqual({ lines: -1, remainder: -2 });
  });

  it("handles line mode and page mode", () => {
    expect(routeWheel(3, 1, 24, 10, 0)).toEqual({ lines: 3, remainder: 0 });
    expect(routeWheel(1.5, 1, 24, 10, 0)).toEqual({ lines: 1, remainder: 0.5 });
    expect(routeWheel(1, 2, 24, 10, 0)).toEqual({ lines: 24, remainder: 0 });
    expect(routeWheel(-1, 2, 24, 10, 0)).toEqual({ lines: -24, remainder: 0 });
  });

  it("never moves more than a screenful in one event", () => {
    expect(routeWheel(100000, 0, 24, 10, 0).lines).toBe(24);
    expect(routeWheel(-100000, 0, 24, 10, 0).lines).toBe(-24);
  });

  it("ignores a zero or non-finite delta and falls back on an unmeasured cell", () => {
    expect(routeWheel(0, 0, 24, 10, 3)).toEqual({ lines: 0, remainder: 3 });
    expect(routeWheel(Number.NaN, 0, 24, 10, 0)).toEqual({ lines: 0, remainder: 0 });
    expect(routeWheel(FALLBACK_CELL_PX * 2, 0, 24, 0, 0).lines).toBe(2);
  });
});

describe("xtermWheelPx", () => {
  it("is xterm's 50 px a wheel tick, whatever pixel delta the browser reports for the notch", () => {
    // One notch up: Chrome reports deltaY -100 on one platform and -53 on another, 120 `wheelDelta` units on both.
    expect(xtermWheelPx({ deltaY: -100, wheelDeltaY: 120 })).toBe(-50);
    expect(xtermWheelPx({ deltaY: -53, wheelDeltaY: 120 })).toBe(-50);
    expect(xtermWheelPx({ deltaY: 100, wheelDeltaY: -120 })).toBe(50);
  });

  it("rounds a small trackpad delta away from zero, so a slow drag still moves", () => {
    expect(xtermWheelPx({ deltaY: 1, wheelDeltaY: -1 })).toBe(1);
    expect(xtermWheelPx({ deltaY: -4, wheelDeltaY: 5 })).toBe(-3);
  });

  it("is null without a usable wheelDeltaY", () => {
    expect(xtermWheelPx({ deltaY: 30 })).toBeNull();
    expect(xtermWheelPx({ deltaY: 30, wheelDeltaY: 0 })).toBeNull();
    expect(xtermWheelPx({ deltaY: 30, wheelDeltaY: Number.NaN })).toBeNull();
  });
});

describe("scrollKey", () => {
  const key = (k: string, mods: Partial<Record<"shiftKey" | "ctrlKey" | "altKey" | "metaKey", boolean>> = {}) => ({
    key: k, shiftKey: false, ctrlKey: false, altKey: false, metaKey: false, ...mods,
  });

  it("maps Shift+Home and Shift+End to the ends of the scroll-back", () => {
    expect(scrollKey(key("Home", { shiftKey: true }))).toBe("top");
    expect(scrollKey(key("End", { shiftKey: true }))).toBe("bottom");
  });

  it("leaves the plain keys, other chords and every other key to the program", () => {
    expect(scrollKey(key("Home"))).toBeNull();
    expect(scrollKey(key("End"))).toBeNull();
    expect(scrollKey(key("Home", { shiftKey: true, ctrlKey: true }))).toBeNull();
    expect(scrollKey(key("End", { shiftKey: true, altKey: true }))).toBeNull();
    expect(scrollKey(key("End", { shiftKey: true, metaKey: true }))).toBeNull();
    expect(scrollKey(key("PageUp", { shiftKey: true }))).toBeNull();
  });
});
