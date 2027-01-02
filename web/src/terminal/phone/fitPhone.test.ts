// T18 — "Fit to phone" arithmetic.

import { describe, expect, it } from "vitest";
import { cellSpan } from "../fitWindow";
import { fitDims, keptTake, wholeFont, type PhoneMeasure } from "./fitPhone";

/** A view over a cell given in CSS px at scale factor `dpr` (the DOM renderer's width keeps its fraction). */
const view = (w: number, h: number, cellW: number, cellH: number, dpr = 1): PhoneMeasure => ({
  visibleWidth: w,
  visibleHeight: h,
  cell: { w: cellW * dpr, h: cellH * dpr, dpr },
});

describe("fitDims", () => {
  it("asks for the most whole cells inside the view", () => {
    expect(fitDims(view(390, 400, 7.2, 17))).toEqual({ cols: 54, rows: 23 });
    // Exactly divisible: no off-by-one.
    expect(fitDims(view(90, 36, 9, 18))).toEqual({ cols: 10, rows: 2 });
  });

  it("counts the screen xterm rounds once, not a cell averaged over the grid on screen", () => {
    // Pixel 7 (scale 2.625) at font 13: a row is 45 device px, 17.14 CSS px. 47 rows are 805.7 px, drawn as
    // 806, and fill the 806 px view. The 40 rows on screen measure 686 px (17.15 each): 806 / 17.15 is 46.99.
    const rows = { visibleWidth: 412, visibleHeight: 806, cell: { w: 7.8 * 2.625, h: 45, dpr: 2.625 } };
    expect(fitDims(rows)).toEqual({ cols: 52, rows: 47 });
    expect(cellSpan(47, 45, 2.625)).toBe(806);
    // The same phone at font 14: 49 columns of 8.4 px are 411.6 px, drawn as 412.
    expect(fitDims(view(412, 806, 8.4, 48 / 2.625, 2.625))?.cols).toBe(49);
    // One more would not fit: the next column and the next row are over the view.
    expect(cellSpan(50, 8.4 * 2.625, 2.625)).toBeGreaterThan(412);
    expect(cellSpan(48, 45, 2.625)).toBeGreaterThan(806);
  });

  it("leaves less than one cell on each axis and never plans past the view", () => {
    const wrong: string[] = [];
    for (const dpr of [1, 2, 2.625, 3]) {
      for (const font of [8, 9, 10, 11, 12, 13, 14, 16, 18, 20, 22, 24]) {
        for (const [w, h] of [[412, 806], [390, 735], [360, 531], [915, 303]]) {
          const cell = { w: 0.6 * font * dpr, h: Math.ceil(1.32 * font * dpr), dpr };
          const d = fitDims({ visibleWidth: w, visibleHeight: h, cell });
          const fills =
            d !== null &&
            cellSpan(d.cols, cell.w, dpr) <= w &&
            cellSpan(d.rows, cell.h, dpr) <= h &&
            cellSpan(d.cols + 1, cell.w, dpr) > w &&
            cellSpan(d.rows + 1, cell.h, dpr) > h;
          if (!fills) wrong.push(`${w}x${h} font ${font} scale ${dpr}: ${d?.cols}x${d?.rows}`);
        }
      }
    }
    expect(wrong).toEqual([]);
  });

  it("is null when anything is unmeasurable", () => {
    const ok = view(390, 400, 7, 17);
    expect(fitDims(null)).toBeNull();
    for (const bad of [
      { ...ok, visibleWidth: 0 },
      { ...ok, visibleHeight: -1 },
      { ...ok, cell: { ...ok.cell, w: 0 } },
      { ...ok, cell: { ...ok.cell, h: Number.NaN } },
      { ...ok, cell: { ...ok.cell, dpr: 0 } },
      { ...ok, visibleWidth: Number.POSITIVE_INFINITY },
      { ...ok, visibleWidth: 3 },
    ]) {
      expect(fitDims(bad)).toBeNull();
    }
  });
});

describe("wholeFont: every column of a kept fit is in the view", () => {
  /** A view of 393 px and a cell of 0.6 of the text size, as the terminal's own font has. */
  const fits = (cols: number) => (px: number) => cols * px * 0.6 <= 393;

  it("is the chosen size while the grid fits at it, and the largest smaller step at which it does otherwise", () => {
    expect(wholeFont(12, fits(54))).toBe(12);
    expect(wholeFont(13, fits(54))).toBe(12);
    expect(wholeFont(12, fits(57))).toBe(11);
    expect(wholeFont(24, fits(54))).toBe(12);
  });

  it("is the chosen size when no size from 9 up shows the whole grid: the view pans then", () => {
    expect(wholeFont(12, fits(72))).toBe(9);
    expect(wholeFont(12, fits(80))).toBe(12);
    expect(wholeFont(8, fits(200))).toBe(8);
  });

  it("is the chosen size while the cell cannot be told", () => {
    expect(wholeFont(12, () => null)).toBe(12);
  });
});

describe("keptTake: when a kept fit takes the grid again", () => {
  const v = view(393, 800, 7.2, 17);
  const o = { resized: false, height: 800 };

  it("does when a column is cut, at the chosen size", () => {
    expect(keptTake(v, { cols: 57, rows: 50 }, o)).toEqual({ cols: 54, rows: 47 });
    expect(keptTake(v, { cols: 200, rows: 50 }, o)).toEqual({ cols: 54, rows: 47 });
  });

  it("does when half the view is empty: the fit was made over the keyboard", () => {
    expect(keptTake(v, { cols: 54, rows: 23 }, { ...o, height: 400 })).toEqual({ cols: 54, rows: 47 });
    // Not in the browser's full screen: that height is gone again after it.
    expect(keptTake(v, { cols: 54, rows: 23 }, { ...o, height: 400, grow: false })).toBeNull();
  });

  it("does not for a grid that is whole, a few rows more or less; a narrower one only once the text size was changed", () => {
    expect(keptTake(v, { cols: 54, rows: 42 }, o)).toBeNull();
    expect(keptTake(v, { cols: 50, rows: 47 }, o)).toBeNull();
    expect(keptTake(v, { cols: 50, rows: 43 }, { ...o, resized: true })).toEqual({ cols: 54, rows: 47 });
  });

  it("the soft keyboard takes no rows", () => {
    expect(keptTake(view(393, 400, 7.2, 17), { cols: 57, rows: 50 }, o)).toEqual({ cols: 54, rows: 47 });
    // A view that is only a little shorter (the browser's own bar) is as high as it is; so is one of another width.
    expect(keptTake(view(393, 740, 7.2, 17), { cols: 57, rows: 50 }, o)).toEqual({ cols: 54, rows: 43 });
    expect(keptTake(view(393, 400, 7.2, 17), { cols: 57, rows: 50 }, { ...o, height: 0 })).toEqual({ cols: 54, rows: 23 });
  });

  it("asks for nothing that cannot be measured or that the daemon refuses", () => {
    expect(keptTake(null, { cols: 57, rows: 50 }, o)).toBeNull();
    expect(keptTake(view(0, 0, 7.2, 17), { cols: 57, rows: 50 }, o)).toBeNull();
    expect(keptTake(view(200, 800, 14.4, 34), { cols: 57, rows: 50 }, o)).toBeNull();
  });
});
