// @vitest-environment jsdom
// FUTERMPOLISH W3 — after a window resize and a grid change the font and the
// Cropped hint equal what a fresh load of the same page and grid gives, even
// when the renderer paints a frame AFTER the fit (a measurement straight after
// `resize()` / `fontSize = n` still shows the previous screen).

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { computeFit, FIT_MAX_INLINE, FIT_MIN_INLINE, type FitResult } from "./fit";
import { __resetCellCache } from "./cellProbe";
import { fitHostNow, fitInputs } from "./fitHost";
import { createFitter } from "./fitter";

// A 0.6 x 1.32 cell (the probe), painted at whole pixels like a browser.
const CW = 0.6;
const CH = 1.32;
beforeEach(() => {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ width: CW * 100 * 20, height: CH * 100 } as DOMRect);
});
afterEach(() => {
  vi.restoreAllMocks();
  __resetCellCache();
});

/**
 * A terminal whose screen repaints only on `paint()` (one frame after the change).
 * `lag: "grid"`: the font is painted at once but a resize only on the next frame
 * (an old column count at the new font); `"both"`: nothing is painted before the frame.
 */
function rig(box: { w: number; h: number }, lag: "grid" | "both" = "grid") {
  const term = { cols: 201, rows: 48, options: { fontSize: 11, fontFamily: "monospace" } };
  let painted = { cols: term.cols, rows: term.rows, font: term.options.fontSize };
  const host = document.createElement("div");
  const screen = document.createElement("div");
  screen.className = "xterm-screen";
  host.appendChild(screen);
  Object.defineProperty(host, "clientWidth", { get: () => box.w, configurable: true });
  Object.defineProperty(host, "clientHeight", { get: () => box.h, configurable: true });
  const fontNow = (): number => (lag === "grid" ? term.options.fontSize : painted.font);
  Object.defineProperty(screen, "offsetWidth", { get: () => painted.cols * Math.floor(fontNow() * CW), configurable: true });
  Object.defineProperty(screen, "offsetHeight", { get: () => painted.rows * Math.floor(fontNow() * CH), configurable: true });
  const paint = (): void => {
    painted = { cols: term.cols, rows: term.rows, font: term.options.fontSize };
  };
  return { term, host, paint };
}

/** `withInputs`: the fitter is told what a pass reads (`fitInputs`), as the panel does, so it can leave passes out. */
function driver(
  r: ReturnType<typeof rig>,
  grid: { cols: number; rows: number },
  box: { w: number; h: number },
  withInputs = false,
) {
  const queue: Array<() => void> = [];
  const results: FitResult[] = [];
  const count = { runs: 0, settled: 0 };
  const bounds = { min: FIT_MIN_INLINE, max: FIT_MAX_INLINE };
  const fitter = createFitter<typeof r.term, HTMLElement>({
    run: (t, h, fresh) => {
      count.runs += 1;
      return fitHostNow(t, h, grid, { ...bounds, fresh });
    },
    key: () => `${grid.cols}x${grid.rows}|${box.w}x${box.h}`,
    inputs: withInputs ? (t, h) => fitInputs(t, h, grid, bounds) : undefined,
    schedule: (fn) => queue.push(fn),
    cancel: () => {
      queue.length = 0;
    },
    onResult: (res) => results.push(res),
    onSettled: () => {
      count.settled += 1;
    },
  });
  /** One frame: the renderer paints, then the scheduled verification runs. */
  const frame = (): void => {
    r.paint();
    const fn = queue.shift();
    fn?.();
  };
  const settle = (): void => {
    for (let i = 0; i < 8; i += 1) frame();
  };
  return { fitter, settle, results, queue, count };
}

/** What a fresh page load gives: the fit planned from nothing, verified on a painted screen. */
function freshFit(grid: { cols: number; rows: number }, box: { w: number; h: number }, lag: "grid" | "both" = "grid"): FitResult {
  const r = rig(box, lag);
  r.term.cols = grid.cols;
  r.term.rows = grid.rows;
  r.paint();
  r.term.options.fontSize = 14;
  const d = driver(r, grid, box);
  d.fitter.refit(r.term, r.host);
  d.settle();
  return d.results[d.results.length - 1];
}

// Each sequence runs twice: as it always did, and with the fitter leaving out the
// passes that cannot decide anything. The fonts and the Cropped hints are the same.
describe.each([
  ["grid", false],
  ["both", false],
  ["grid", true],
  ["both", true],
] as const)("fitter: the sequence from the field report (renderer lag: %s, passes left out: %s)", (lag, withInputs) => {
  it("box shrink then grid changes end on the fresh-load result (font, Cropped)", () => {
    const box = { w: 1380, h: 700 };
    const grid = { cols: 201, rows: 48 };
    const r = rig(box, lag);
    const d = driver(r, grid, box, withInputs);
    d.fitter.refit(r.term, r.host);
    d.settle();
    // The window shrinks: same grid, a smaller box.
    box.w = 1230;
    box.h = 576;
    d.fitter.refit(r.term, r.host);
    d.settle();
    for (const g of [
      { cols: 80, rows: 24 },
      { cols: 120, rows: 40 },
      { cols: 201, rows: 48 },
    ]) {
      grid.cols = g.cols;
      grid.rows = g.rows;
      r.term.cols = g.cols;
      r.term.rows = g.rows;
      // The fit runs right after resize(): the screen is still the old one.
      d.fitter.refit(r.term, r.host);
      d.settle();
      const want = freshFit(g, box, lag);
      const last = d.results[d.results.length - 1];
      expect({ grid: g, font: last.fontSize, cropped: last.cropped }).toEqual({ grid: g, font: want.fontSize, cropped: want.cropped });
      expect(r.term.options.fontSize).toBe(want.fontSize);
    }
  });

  it("80x24 after a cropped 201x48 grows to the planned font and drops Cropped (the 14 + Cropped defect)", () => {
    const box = { w: 1230, h: 576 };
    const grid = { cols: 201, rows: 48 };
    const r = rig(box, lag);
    r.term.options.fontSize = 9;
    r.paint();
    const d = driver(r, grid, box, withInputs);
    d.fitter.refit(r.term, r.host);
    d.settle();
    grid.cols = 80;
    grid.rows = 24;
    r.term.cols = 80;
    r.term.rows = 24;
    d.fitter.refit(r.term, r.host);
    d.settle();
    const want = computeFit({ width: 1230, height: 576, cols: 80, rows: 24, cellW: CW, cellH: CH, min: FIT_MIN_INLINE, max: FIT_MAX_INLINE });
    expect(r.term.options.fontSize).toBe(want.fontSize);
    expect(d.results[d.results.length - 1].cropped).toEqual({ x: false, y: false });
  });

  it("Cropped is true exactly when the floor font cannot hold the grid", () => {
    const box = { w: 800, h: 576 };
    const grid = { cols: 201, rows: 48 };
    const r = rig(box, lag);
    const d = driver(r, grid, box, withInputs);
    d.fitter.refit(r.term, r.host);
    d.settle();
    expect(r.term.options.fontSize).toBe(FIT_MIN_INLINE);
    expect(d.results[d.results.length - 1].cropped.x).toBe(true);
    grid.cols = 100;
    grid.rows = 24;
    r.term.cols = 100;
    r.term.rows = 24;
    d.fitter.refit(r.term, r.host);
    d.settle();
    expect(d.results[d.results.length - 1].cropped).toEqual({ x: false, y: false });
  });
});

describe("fitter: no ratchet, no stale passes", () => {
  it("repeated refits of the same grid in the same box never shrink the font", () => {
    const box = { w: 1230, h: 576 };
    const grid = { cols: 120, rows: 40 };
    const r = rig(box);
    const d = driver(r, grid, box);
    d.fitter.refit(r.term, r.host);
    d.settle();
    const first = r.term.options.fontSize;
    for (let i = 0; i < 10; i += 1) {
      d.fitter.refit(r.term, r.host);
      d.settle();
    }
    expect(r.term.options.fontSize).toBe(first);
  });

  it("a verification pass always follows the fit, and stops once the font is stable", () => {
    const box = { w: 1230, h: 576 };
    const grid = { cols: 120, rows: 40 };
    const r = rig(box);
    const d = driver(r, grid, box);
    d.fitter.refit(r.term, r.host);
    expect(d.queue.length).toBe(1);
    d.settle();
    expect(d.queue.length).toBe(0);
    expect(d.results.length).toBeLessThanOrEqual(4);
  });

  it("a newer refit cancels the verification of the older one", () => {
    const box = { w: 1230, h: 576 };
    const grid = { cols: 120, rows: 40 };
    const r = rig(box);
    const d = driver(r, grid, box);
    d.fitter.refit(r.term, r.host);
    const stale = d.queue[0];
    d.fitter.refit(r.term, r.host);
    const before = d.results.length;
    stale();
    expect(d.results.length).toBe(before);
  });

  it("dispose stops pending passes", () => {
    const box = { w: 1230, h: 576 };
    const r = rig(box);
    const d = driver(r, { cols: 120, rows: 40 }, box);
    d.fitter.refit(r.term, r.host);
    const pending = d.queue[0];
    d.fitter.dispose();
    const before = d.results.length;
    pending?.();
    expect(d.results.length).toBe(before);
  });
});

describe("fitter: a pass that could decide nothing is not run (inputs)", () => {
  /** A 120x40 terminal, painted, in a box where it fits at one stable font. */
  function settledRig() {
    const box = { w: 1230, h: 576 };
    const grid = { cols: 120, rows: 40 };
    const r = rig(box);
    r.term.cols = grid.cols;
    r.term.rows = grid.rows;
    r.paint();
    const d = driver(r, grid, box, true);
    return { box, grid, r, d };
  }

  it("a refit with identical inputs runs no pass, keeps the font and still settles", () => {
    const { r, d } = settledRig();
    d.fitter.refit(r.term, r.host);
    d.settle();
    // The fit and the verification after it.
    expect(d.count.runs).toBe(2);
    const font = r.term.options.fontSize;
    for (let i = 0; i < 5; i += 1) {
      d.fitter.refit(r.term, r.host);
      d.settle();
    }
    expect(d.count.runs).toBe(2);
    expect(r.term.options.fontSize).toBe(font);
    expect(d.count.settled).toBe(6);
    expect(d.queue.length).toBe(0);
  });

  it("a changed box runs, verifies, and lands on the fresh-load result", () => {
    const { box, grid, r, d } = settledRig();
    d.fitter.refit(r.term, r.host);
    d.settle();
    const before = d.count.runs;
    box.w = 700;
    d.fitter.refit(r.term, r.host);
    d.settle();
    expect(d.count.runs).toBeGreaterThanOrEqual(before + 2);
    const want = freshFit(grid, box);
    expect(r.term.options.fontSize).toBe(want.fontSize);
    expect(d.results[d.results.length - 1].cropped).toEqual(want.cropped);
  });

  it("a font changed behind the fitter's back (the phone's step) is an input: the refit runs and restores the fit", () => {
    const { r, d } = settledRig();
    d.fitter.refit(r.term, r.host);
    d.settle();
    const font = r.term.options.fontSize;
    const before = d.count.runs;
    r.term.options.fontSize = 18;
    d.fitter.refit(r.term, r.host);
    d.settle();
    expect(d.count.runs).toBeGreaterThan(before);
    expect(r.term.options.fontSize).toBe(font);
  });

  it("refits that arrive while the verification is armed are merged into it: one pass, one verification, one settle", () => {
    const { r, d } = settledRig();
    // createTerminal, the host effect and the ResizeObserver's first callback.
    d.fitter.refit(r.term, r.host);
    d.fitter.refit(r.term, r.host);
    d.fitter.refit(r.term, r.host);
    expect(d.count.runs).toBe(1);
    expect(d.queue.length).toBe(1);
    d.settle();
    expect(d.count.runs).toBe(2);
    expect(d.count.settled).toBe(1);
  });

  it("a paint that lands before the next refit is a changed input: that refit is not merged", () => {
    const box = { w: 1230, h: 576 };
    const grid = { cols: 120, rows: 40 };
    const r = rig(box, "both");
    // The grid was just resized: the screen still shows 201x48.
    r.term.cols = grid.cols;
    r.term.rows = grid.rows;
    const d = driver(r, grid, box, true);
    d.fitter.refit(r.term, r.host);
    expect(d.count.runs).toBe(1);
    r.paint();
    d.fitter.refit(r.term, r.host);
    expect(d.count.runs).toBe(2);
    d.settle();
    const want = freshFit(grid, box, "both");
    expect(r.term.options.fontSize).toBe(want.fontSize);
    expect(d.results[d.results.length - 1].cropped).toEqual(want.cropped);
  });

  it("without inputs every refit runs its pass (nothing is assumed)", () => {
    const box = { w: 1230, h: 576 };
    const grid = { cols: 120, rows: 40 };
    const r = rig(box);
    const d = driver(r, grid, box);
    d.fitter.refit(r.term, r.host);
    d.settle();
    const before = d.count.runs;
    d.fitter.refit(r.term, r.host);
    d.settle();
    expect(d.count.runs).toBe(before + 2);
  });
});

describe("the settled seam (onPending / onSettled)", () => {
  function seamRig() {
    const events: string[] = [];
    const queue: Array<() => void> = [];
    const r = rig({ w: 1200, h: 600 });
    const grid = { cols: 201, rows: 48 };
    const fitter = createFitter<typeof r.term, HTMLElement>({
      run: (t, h, fresh) => fitHostNow(t, h, grid, { min: FIT_MIN_INLINE, max: FIT_MAX_INLINE, fresh }),
      key: () => "k",
      schedule: (fn) => queue.push(fn),
      cancel: () => {
        queue.length = 0;
      },
      onResult: () => events.push("result"),
      onPending: () => events.push("pending"),
      onSettled: () => events.push("settled"),
    });
    const frame = (): void => {
      r.paint();
      queue.shift()?.();
    };
    return { events, queue, r, fitter, frame };
  }

  it("is pending at the refit and settles exactly once, after the last pass and never between passes", () => {
    const s = seamRig();
    s.fitter.refit(s.r.term, s.r.host);
    expect(s.events[0]).toBe("pending");
    expect(s.events).not.toContain("settled");
    for (let i = 0; i < 8; i += 1) s.frame();
    expect(s.events.filter((e) => e === "settled")).toHaveLength(1);
    expect(s.events[s.events.length - 1]).toBe("settled");
    // Every result precedes the single settled call.
    expect(s.events.lastIndexOf("result")).toBeLessThan(s.events.indexOf("settled"));
  });

  it("a new refit while a verification is pending cancels the earlier settle", () => {
    const s = seamRig();
    s.fitter.refit(s.r.term, s.r.host);
    expect(s.queue.length).toBe(1);
    s.fitter.refit(s.r.term, s.r.host);
    expect(s.events.filter((e) => e === "pending")).toHaveLength(2);
    expect(s.events).not.toContain("settled");
    for (let i = 0; i < 8; i += 1) s.frame();
    expect(s.events.filter((e) => e === "settled")).toHaveLength(1);
  });

  it("dispose while pending never settles", () => {
    const s = seamRig();
    s.fitter.refit(s.r.term, s.r.host);
    s.fitter.dispose();
    for (let i = 0; i < 4; i += 1) s.frame();
    expect(s.events).not.toContain("settled");
  });
});
