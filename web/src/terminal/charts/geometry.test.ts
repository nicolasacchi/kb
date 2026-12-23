// TERMUI — the chart kit's maths: clamping, scaling, clipping, and that no
// input (empty, flat, NaN, infinite) ever yields a non-finite coordinate.
import { describe, expect, it } from "vitest";
import { MIN_SLICE, barSegments, clampPct, ribbonRects, ringDash, sizeOr, sparkPoints, type Slice } from "./geometry";
import { toneForContext } from "./tone";

const widths = (s: readonly Slice[]): number[] => s.map((x) => x.width);
const sum = (ns: readonly number[]): number => ns.reduce((a, b) => a + b, 0);

describe("clampPct", () => {
  it("clamps to 0..100 and keeps what is inside", () => {
    expect(clampPct(-5)).toBe(0);
    expect(clampPct(140)).toBe(100);
    expect(clampPct(64.5)).toBe(64.5);
  });

  it("treats null, NaN and the infinities as 0", () => {
    expect(clampPct(null)).toBe(0);
    expect(clampPct(undefined)).toBe(0);
    expect(clampPct(Number.NaN)).toBe(0);
    expect(clampPct(Number.POSITIVE_INFINITY)).toBe(0);
    expect(clampPct(Number.NEGATIVE_INFINITY)).toBe(0);
  });
});

describe("sizeOr", () => {
  it("keeps a positive finite size and falls back for anything else", () => {
    expect(sizeOr(64, 40)).toBe(64);
    expect(sizeOr(undefined, 40)).toBe(40);
    expect(sizeOr(0, 40)).toBe(40);
    expect(sizeOr(-3, 40)).toBe(40);
    expect(sizeOr(Number.NaN, 40)).toBe(40);
    expect(sizeOr(Number.POSITIVE_INFINITY, 40)).toBe(40);
  });
});

describe("sparkPoints", () => {
  it("returns no points for empty input", () => {
    expect(sparkPoints([], 100, 20)).toEqual([]);
  });

  it("puts a single point at the right edge on the middle line", () => {
    expect(sparkPoints([5], 100, 20)).toEqual([{ x: 100, y: 10 }]);
  });

  it("spreads x evenly and maps the data range bottom to top", () => {
    expect(sparkPoints([0, 5, 10], 100, 20)).toEqual([
      { x: 0, y: 20 },
      { x: 50, y: 10 },
      { x: 100, y: 0 },
    ]);
  });

  it("draws a flat series on the middle line", () => {
    expect(sparkPoints([3, 3, 3], 100, 20)).toEqual([
      { x: 0, y: 10 },
      { x: 50, y: 10 },
      { x: 100, y: 10 },
    ]);
  });

  it("skips NaN and infinite values instead of plotting them", () => {
    expect(sparkPoints([0, Number.NaN, 10, Number.POSITIVE_INFINITY], 100, 20)).toEqual([
      { x: 0, y: 20 },
      { x: 100, y: 0 },
    ]);
    expect(sparkPoints([Number.NaN, Number.NEGATIVE_INFINITY], 100, 20)).toEqual([]);
  });

  it("uses a fixed min/max scale and clamps values outside it", () => {
    expect(sparkPoints([50, 50], 100, 20, 0, 100).map((p) => p.y)).toEqual([10, 10]);
    expect(sparkPoints([-40, 250], 100, 20, 0, 100).map((p) => p.y)).toEqual([20, 0]);
  });

  it("ignores a non-finite min or max and falls back to the data's own", () => {
    expect(sparkPoints([0, 10], 100, 20, Number.NaN, Number.POSITIVE_INFINITY).map((p) => p.y)).toEqual([20, 0]);
  });

  it("centres the line when the scale has no range (min at or above max)", () => {
    expect(sparkPoints([1, 2], 100, 20, 5, 5).map((p) => p.y)).toEqual([10, 10]);
    expect(sparkPoints([1, 2], 100, 20, 9, 3).map((p) => p.y)).toEqual([10, 10]);
  });

  it("stays finite for a non-finite or negative box", () => {
    for (const [w, h] of [
      [Number.NaN, 20],
      [100, Number.POSITIVE_INFINITY],
      [-10, -10],
    ] as const) {
      for (const p of sparkPoints([1, 2, 3], w, h)) {
        expect(Number.isFinite(p.x)).toBe(true);
        expect(Number.isFinite(p.y)).toBe(true);
      }
    }
  });
});

describe("ringDash", () => {
  const c = 2 * Math.PI * 10;

  it("strokes the value's share of the circumference", () => {
    const half = ringDash(50, 10);
    expect(half.circumference).toBeCloseTo(c, 6);
    expect(half.dash).toBeCloseTo(c / 2, 6);
    expect(half.gap).toBeCloseTo(c / 2, 6);
  });

  it("clamps: nothing for null or below zero, the full circle above 100", () => {
    expect(ringDash(null, 10).dash).toBe(0);
    expect(ringDash(null, 10).gap).toBeCloseTo(c, 6);
    expect(ringDash(-20, 10).dash).toBe(0);
    expect(ringDash(150, 10).dash).toBeCloseTo(c, 6);
    expect(ringDash(150, 10).gap).toBe(0);
  });

  it("is all zero for NaN input or an unusable radius", () => {
    expect(ringDash(Number.NaN, 10).dash).toBe(0);
    expect(ringDash(50, Number.NaN)).toEqual({ circumference: 0, dash: 0, gap: 0 });
    expect(ringDash(50, -4)).toEqual({ circumference: 0, dash: 0, gap: 0 });
    expect(ringDash(50, Number.POSITIVE_INFINITY)).toEqual({ circumference: 0, dash: 0, gap: 0 });
  });
});

describe("ribbonRects", () => {
  // A 100 s window drawn 100 units wide: one second is one unit.
  const rects = (spans: readonly { from: number; to: number }[]) => ribbonRects(spans, 100, 200, 100);

  it("returns nothing for no spans", () => {
    expect(rects([])).toEqual([]);
  });

  it("places a span inside the window by its share of the time", () => {
    expect(rects([{ from: 120, to: 150 }])).toEqual([{ index: 0, x: 20, width: 30 }]);
  });

  it("clips a span at the left edge, at the right edge, and at both", () => {
    expect(rects([{ from: 50, to: 110 }])).toEqual([{ index: 0, x: 0, width: 10 }]);
    expect(rects([{ from: 190, to: 500 }])).toEqual([{ index: 0, x: 90, width: 10 }]);
    expect(rects([{ from: 0, to: 1000 }])).toEqual([{ index: 0, x: 0, width: 100 }]);
  });

  it("drops spans outside the window, including ones that only touch an edge", () => {
    expect(
      rects([
        { from: 0, to: 100 },
        { from: 200, to: 300 },
        { from: 10, to: 20 },
      ]),
    ).toEqual([]);
  });

  it("draws a sub-unit span at the minimum width, kept inside the right edge", () => {
    expect(rects([{ from: 150, to: 150.2 }])).toEqual([{ index: 0, x: 50, width: MIN_SLICE }]);
    const atEdge = rects([{ from: 199.9, to: 200 }])[0];
    expect(atEdge?.width).toBe(MIN_SLICE);
    expect(atEdge?.x).toBe(100 - MIN_SLICE);
  });

  it("drops empty, inverted and non-finite spans and keeps the others' input index", () => {
    expect(
      rects([
        { from: 130, to: 130 },
        { from: 160, to: 140 },
        { from: Number.NaN, to: 150 },
        { from: 110, to: Number.POSITIVE_INFINITY },
        { from: 110, to: 120 },
      ]),
    ).toEqual([{ index: 4, x: 10, width: 10 }]);
  });

  it("draws nothing for an empty, inverted or non-finite window or a zero width", () => {
    const span = [{ from: 0, to: 1000 }];
    expect(ribbonRects(span, 100, 100, 100)).toEqual([]);
    expect(ribbonRects(span, 200, 100, 100)).toEqual([]);
    expect(ribbonRects(span, Number.NaN, 200, 100)).toEqual([]);
    expect(ribbonRects(span, 100, Number.POSITIVE_INFINITY, 100)).toEqual([]);
    expect(ribbonRects(span, 100, 200, 0)).toEqual([]);
    expect(ribbonRects(span, 100, 200, Number.NaN)).toEqual([]);
  });
});

describe("barSegments", () => {
  it("returns nothing for empty input and for a zero total", () => {
    expect(barSegments([], 100)).toEqual([]);
    expect(barSegments([0, 0, 0], 100)).toEqual([]);
  });

  it("lays out shares of the total side by side", () => {
    expect(barSegments([1, 1, 2], 100)).toEqual([
      { index: 0, x: 0, width: 25 },
      { index: 1, x: 25, width: 25 },
      { index: 2, x: 50, width: 50 },
    ]);
  });

  it("drops zero, negative, NaN and infinite values and keeps the others' input index", () => {
    expect(barSegments([0, 3, Number.NaN, -2, Number.POSITIVE_INFINITY, 1], 100)).toEqual([
      { index: 1, x: 0, width: 75 },
      { index: 5, x: 75, width: 25 },
    ]);
    expect(barSegments([-1, Number.NaN, Number.NEGATIVE_INFINITY], 100)).toEqual([]);
  });

  it("separates neighbours by the gap and still ends on the edge", () => {
    expect(barSegments([1, 1], 100, 2)).toEqual([
      { index: 0, x: 0, width: 49 },
      { index: 1, x: 51, width: 49 },
    ]);
    expect(barSegments([7], 100, 2)).toEqual([{ index: 0, x: 0, width: 100 }]);
  });

  it("keeps a tiny share visible at the minimum width and takes it from the rest", () => {
    const s = barSegments([1, 999], 100);
    expect(s[0]?.width).toBe(MIN_SLICE);
    expect(s[1]?.x).toBe(MIN_SLICE);
    expect(s[1]?.width).toBeCloseTo(100 - MIN_SLICE, 9);
  });

  it("re-checks the floor after pinning: a share pushed under it is pinned too", () => {
    // 12 of 1200 is exactly one unit until the 1 beside it is raised to the floor.
    const s = barSegments([1, 12, 1187], 100);
    expect(widths(s).slice(0, 2)).toEqual([MIN_SLICE, MIN_SLICE]);
    expect(sum(widths(s))).toBeCloseTo(100, 9);
  });

  it("falls back to plain shares with no gap when the bar is narrower than its segments", () => {
    const s = barSegments([1, 1, 1], 2, 1);
    expect(s).toHaveLength(3);
    expect(sum(widths(s))).toBeCloseTo(2, 9);
    expect(s[2] && s[2].x + s[2].width).toBeCloseTo(2, 9);
    for (const w of widths(s)) expect(w).toBeGreaterThan(0);
  });

  it("draws nothing for a zero or non-finite width and ignores a non-finite gap", () => {
    expect(barSegments([1, 2], 0)).toEqual([]);
    expect(barSegments([1, 2], Number.NaN)).toEqual([]);
    expect(barSegments([1, 1], 100, Number.NaN)).toEqual([
      { index: 0, x: 0, width: 50 },
      { index: 1, x: 50, width: 50 },
    ]);
  });
});

describe("toneForContext", () => {
  it("is calm below 70, a warning from 70, an error from 90", () => {
    expect(toneForContext(0)).toBe("accent");
    expect(toneForContext(69.9)).toBe("accent");
    expect(toneForContext(70)).toBe("warn");
    expect(toneForContext(89.9)).toBe("warn");
    expect(toneForContext(90)).toBe("err");
    expect(toneForContext(100)).toBe("err");
  });

  it("is calm for an unknown reading", () => {
    expect(toneForContext(null)).toBe("accent");
    expect(toneForContext(Number.NaN)).toBe("accent");
  });
});
