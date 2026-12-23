import { describe, expect, it } from "vitest";
import { cellSpan, cellsThatFit, GRID_BOUNDS, fitWindowDims, renderedCell } from "./fitWindow";
import { TERM_FONT_DEFAULT } from "./termFont";

const m = (width: number, height: number) => ({ width, height, cellW: 0.6, cellH: 1.3 });

describe("renderedCell mirrors xterm's rounding", () => {
  // Glyph boxes as a browser's canvas reported them for the terminal font, with the screen
  // xterm really rendered (120x40 grid) at four scale factors: predicted == rendered in each.
  it.each([
    // font, glyph box (CSS px), scale factor, device cell, rendered 120x40 screen (CSS px)
    [9, { width: 5, height: 12 }, 1, { w: 5, h: 12 }, [600, 480]],
    [14, { width: 8, height: 18 }, 1, { w: 8, h: 18 }, [960, 720]],
    [20, { width: 12, height: 26 }, 1, { w: 12, h: 26 }, [1440, 1040]],
    [9, { width: 5, height: 12 }, 1.25, { w: 6, h: 15 }, [576, 480]],
    [10, { width: 6, height: 13 }, 1.25, { w: 7, h: 17 }, [672, 544]],
    [14, { width: 8, height: 18 }, 1.25, { w: 10, h: 23 }, [960, 736]],
    [19, { width: 11, height: 25 }, 1.25, { w: 13, h: 32 }, [1248, 1024]],
    [9, { width: 5, height: 12 }, 1.5, { w: 7, h: 18 }, [560, 480]],
    [10, { width: 6, height: 13 }, 1.5, { w: 9, h: 20 }, [720, 533]],
    [13, { width: 8, height: 17 }, 1.5, { w: 12, h: 26 }, [960, 693]],
    [14, { width: 8, height: 18 }, 1.5, { w: 12, h: 27 }, [960, 720]],
    [16, { width: 10, height: 21 }, 1.5, { w: 15, h: 32 }, [1200, 853]],
    [11, { width: 7, height: 14 }, 2, { w: 14, h: 28 }, [840, 560]],
    [14, { width: 8, height: 18 }, 2, { w: 16, h: 36 }, [960, 720]],
  ] as const)("font %d, glyph %o at scale %d", (_font, char, dpr, cell, screen) => {
    expect(renderedCell(char, { dpr })).toEqual(cell);
    expect([cellSpan(120, cell.w, dpr), cellSpan(40, cell.h, dpr)]).toEqual(screen);
  });

  it("a fractional glyph box: WebGL floors the width to device pixels, the DOM renderer keeps it; both ceil the height", () => {
    const char = { width: 8.4, height: 18.48 };
    expect(renderedCell(char, { dpr: 1 })).toEqual({ w: 8, h: 19 });
    expect(renderedCell(char, { dpr: 1, renderer: "dom" })).toEqual({ w: 8.4, h: 19 });
    expect(renderedCell(char, { dpr: 2 })).toEqual({ w: 16, h: 37 });
    expect(renderedCell(char, { dpr: 1.5 })).toEqual({ w: 12, h: 28 });
  });

  it("the line height scales the cell (floored) and the letter spacing widens it (rounded)", () => {
    const char = { width: 8, height: 18 };
    expect(renderedCell(char, { dpr: 1, lineHeight: 1.2 })).toEqual({ w: 8, h: 21 });
    expect(renderedCell(char, { dpr: 2, lineHeight: 1.2 })).toEqual({ w: 16, h: 43 });
    expect(renderedCell(char, { dpr: 1, letterSpacing: 1 })).toEqual({ w: 9, h: 18 });
    expect(renderedCell(char, { dpr: 1, letterSpacing: 0.4 })).toEqual({ w: 8, h: 18 });
  });

  it("is null for a box or a scale factor that cannot be a cell", () => {
    expect(renderedCell({ width: 0, height: 18 }, { dpr: 1 })).toBeNull();
    expect(renderedCell({ width: 8, height: Number.NaN }, { dpr: 1 })).toBeNull();
    expect(renderedCell({ width: 8, height: 18 }, { dpr: 0 })).toBeNull();
    expect(renderedCell({ width: 0.3, height: 18 }, { dpr: 1 })).toBeNull();
  });
});

describe("cellsThatFit", () => {
  it("is the most cells whose rendered span fits, with under one cell left over", () => {
    for (const [px, cell, dpr] of [
      [862, 8, 1],
      [614, 18, 1],
      [614, 23, 1.25],
      [1210, 10, 1.25],
      [614, 27, 1.5],
      [974, 27, 1.5],
      [1850, 16, 2],
      [974, 36, 2],
    ] as const) {
      const n = cellsThatFit(px, cell, dpr);
      expect(cellSpan(n, cell, dpr)).toBeLessThanOrEqual(px);
      expect(cellSpan(n + 1, cell, dpr)).toBeGreaterThan(px);
    }
    expect(cellsThatFit(862, 8, 1)).toBe(107);
    expect(cellsThatFit(614, 18, 1)).toBe(34);
    expect(cellsThatFit(614, 23, 1.25)).toBe(33);
  });

  it("counts by the rounded canvas, as xterm sizes it: a span that rounds down to the box fits", () => {
    // 2 cells of 7 device px at scale 1.5 are 9.33 CSS px: xterm's screen is 9 px wide.
    expect(cellsThatFit(9, 7, 1.5)).toBe(2);
    // 3 cells of 9 device px at scale 2 are 13.5 CSS px: the screen rounds up to 14 and does not fit 13.
    expect(cellsThatFit(13, 9, 2)).toBe(2);
  });

  it("is 0 when nothing fits or the input is not a size", () => {
    expect(cellsThatFit(3, 8, 1)).toBe(0);
    expect(cellsThatFit(0, 8, 1)).toBe(0);
    expect(cellsThatFit(100, 0, 1)).toBe(0);
    expect(cellsThatFit(100, 8, Number.NaN)).toBe(0);
  });
});

describe("fitWindowDims", () => {
  it("plans from the rendered cell: the grid fills the window, where the font's fractional cell falls short", () => {
    const win = { width: 862, height: 614, cellW: 0.6, cellH: 1.32 };
    // 8.4 x 18.48 px per cell by the font alone.
    expect(fitWindowDims(win)).toEqual({ cols: 102, rows: 33 });
    // xterm renders 8 x 18: five more columns and one more row fit.
    expect(fitWindowDims({ ...win, cell: { w: 8, h: 18, dpr: 1 } })).toEqual({ cols: 107, rows: 34 });
    expect(fitWindowDims({ ...win, cell: { w: 10, h: 23, dpr: 1.25 } })).toEqual({ cols: 107, rows: 33 });
    expect(fitWindowDims({ ...win, cell: { w: 12, h: 27, dpr: 1.5 } })).toEqual({ cols: 107, rows: 34 });
    expect(fitWindowDims({ ...win, cell: { w: 16, h: 36, dpr: 2 } })).toEqual({ cols: 107, rows: 34 });
  });

  it("without a rendered cell, measures the window at the 14px reference font", () => {
    expect(TERM_FONT_DEFAULT).toBe(14);
    // 1400 / (0.6 * 14) = 166.6 ; 800 / (1.3 * 14) = 43.9
    expect(fitWindowDims(m(1400, 800))).toEqual({ cols: 166, rows: 43 });
    // A cell that is not a size is no cell.
    expect(fitWindowDims({ ...m(1400, 800), cell: { w: 0, h: 18, dpr: 1 } })).toEqual({ cols: 166, rows: 43 });
  });

  it("clamps to the daemon bounds on both sides, with either cell", () => {
    expect(fitWindowDims(m(100, 40))).toEqual({ cols: GRID_BOUNDS.minCols, rows: GRID_BOUNDS.minRows });
    expect(fitWindowDims(m(100000, 100000))).toEqual({ cols: GRID_BOUNDS.maxCols, rows: GRID_BOUNDS.maxRows });
    const cell = { w: 8, h: 18, dpr: 1 };
    expect(fitWindowDims({ ...m(100, 40), cell })).toEqual({ cols: GRID_BOUNDS.minCols, rows: GRID_BOUNDS.minRows });
    expect(fitWindowDims({ ...m(100000, 100000), cell })).toEqual({ cols: GRID_BOUNDS.maxCols, rows: GRID_BOUNDS.maxRows });
    expect(GRID_BOUNDS).toEqual({ minCols: 20, maxCols: 500, minRows: 5, maxRows: 200 });
  });

  it("is null for an unmeasurable window", () => {
    expect(fitWindowDims(null)).toBeNull();
    expect(fitWindowDims(m(0, 800))).toBeNull();
    expect(fitWindowDims(m(1400, Number.NaN))).toBeNull();
    expect(fitWindowDims({ width: 1400, height: 800, cellW: 0, cellH: 1.3 })).toBeNull();
  });
});
