import { describe, expect, it } from "vitest";
import { FALLBACK_CELL_PX, routeWheel } from "./termWheel";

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
