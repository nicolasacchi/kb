import { describe, expect, it } from "vitest";
import {
  fitAttention,
  fitMismatch,
  MISMATCH_WHY,
  mismatchSentence,
  settledSlack,
  settleFit,
  UNUSED_COLS,
  UNUSED_ROWS,
  type PanelFit,
  type SettledFit,
} from "./fitMismatch";

// A 120x40 grid of 7x16 px cells.
const settled = (o: Partial<SettledFit> = {}): SettledFit => ({ right: 0, bottom: 0, cellW: 7, cellH: 16, cols: 120, rows: 40, cropped: false, ...o });

describe("fitMismatch: does the settled grid match the window", () => {
  it.each([
    ["an exact fit", {}, null],
    ["less than a cell on both axes", { right: 6, bottom: 15 }, null],
    ["one px short of three rows under the last row", { bottom: UNUSED_ROWS * 16 - 1 }, null],
    ["exactly three rows under the last row", { bottom: UNUSED_ROWS * 16 }, "unused"],
    ["a wide band under the last row", { bottom: 218 }, "unused"],
    ["one px short of ten columns beside the last column", { right: UNUSED_COLS * 7 - 1 }, null],
    ["exactly ten columns beside the last column", { right: UNUSED_COLS * 7 }, "unused"],
    ["both under their thresholds", { right: UNUSED_COLS * 7 - 1, bottom: UNUSED_ROWS * 16 - 1 }, null],
    ["the fit said an axis is cropped", { cropped: true }, "cropped"],
    ["cropped wins over room on the other axis", { cropped: true, bottom: 300 }, "cropped"],
    ["a screen wider than the host", { right: -143, bottom: 38 }, "cropped"],
    ["a screen taller than the host", { right: 2, bottom: -1 }, "cropped"],
  ] as const)("%s", (_name, o, want) => {
    expect(fitMismatch(settled(o))).toBe(want);
  });

  it("the thresholds are in cells, not px: a larger cell needs a larger band", () => {
    expect(fitMismatch(settled({ cellH: 20, bottom: 59 }))).toBeNull();
    expect(fitMismatch(settled({ cellH: 20, bottom: 60 }))).toBe("unused");
    expect(fitMismatch(settled({ cellW: 9, right: 89 }))).toBeNull();
    expect(fitMismatch(settled({ cellW: 9, right: 90 }))).toBe("unused");
  });

  it.each([
    ["nothing settled yet", null],
    ["undefined", undefined],
    ["a slack that is not a number", settled({ bottom: Number.NaN })],
    ["an infinite slack", settled({ right: Number.POSITIVE_INFINITY })],
    ["no cell width", settled({ cellW: 0, right: 500 })],
    ["no cell height", settled({ cellH: Number.NaN, bottom: 500 })],
    ["a cropped flag without a cell to measure with", settled({ cropped: true, cellW: 0 })],
  ] as const)("missing numbers are no mismatch: %s", (_name, s) => {
    expect(fitMismatch(s)).toBeNull();
  });

  it("says why, as the tooltip's tail and as a sentence", () => {
    expect(MISMATCH_WHY.unused).toBe("the grid leaves room unused in this window");
    expect(MISMATCH_WHY.cropped).toBe("the grid is larger than this window");
    expect(mismatchSentence("unused")).toBe("The grid leaves room unused in this window");
    expect(mismatchSentence("cropped")).toBe("The grid is larger than this window");
  });
});

describe("settledSlack: the settled measure from what the fit wrote", () => {
  it("reads right x bottom and divides the screen's box by the grid", () => {
    // Host 862x614, screen 840x560: 22 px beside, 54 px under.
    expect(settledSlack("22x54", { width: 862, height: 614 }, { cols: 120, rows: 40 })).toEqual({
      right: 22,
      bottom: 54,
      cellW: 7,
      cellH: 14,
      cols: 120,
      rows: 40,
    });
  });

  it("keeps a negative slack (a cropped axis): the screen is larger than the host", () => {
    const s = settledSlack("-143x38", { width: 862, height: 614 }, { cols: 201, rows: 48 });
    expect(s?.right).toBe(-143);
    expect(s?.cellW).toBe(5);
    expect(s?.cellH).toBe(12);
  });

  it.each([
    ["no attribute", null, { width: 862, height: 614 }, { cols: 120, rows: 40 }],
    ["an attribute that is not two whole numbers", "6.5x2", { width: 862, height: 614 }, { cols: 120, rows: 40 }],
    ["garbage", "pending", { width: 862, height: 614 }, { cols: 120, rows: 40 }],
    ["no grid", "6x2", { width: 862, height: 614 }, { cols: 0, rows: 0 }],
    ["a host with no box", "0x0", { width: 0, height: 0 }, { cols: 120, rows: 40 }],
  ] as const)("is null for %s", (_name, attr, host, grid) => {
    expect(settledSlack(attr, host, grid)).toBeNull();
  });
});

describe("settleFit: the panel's state after a settle", () => {
  const pass: PanelFit = { fontSize: 14, cropped: { x: false, y: false }, settled: null };
  const slack = { right: 22, bottom: 54, cellW: 7, cellH: 14, cols: 120, rows: 40 };

  it("stores the measure with the last pass's crop", () => {
    expect(settleFit(pass, slack)?.settled).toEqual({ ...slack, cropped: false });
    expect(settleFit({ ...pass, cropped: { x: true, y: false } }, slack)?.settled?.cropped).toBe(true);
    expect(settleFit({ ...pass, cropped: { x: false, y: true } }, slack)?.settled?.cropped).toBe(true);
  });

  it("is the same object when the settle found what the last one found, so nothing re-renders", () => {
    const once = settleFit(pass, slack)!;
    expect(settleFit(once, { ...slack })).toBe(once);
    expect(settleFit(pass, null)).toBe(pass);
    expect(settleFit(once, { ...slack, bottom: 2 })).not.toBe(once);
  });

  it("forgets the measure when nothing is rendered, and stays null before any pass", () => {
    const once = settleFit(pass, slack)!;
    expect(settleFit(once, null)).toEqual({ ...pass, settled: null });
    expect(settleFit(null, slack)).toBeNull();
  });
});

describe("fitAttention: what the Fit icon shows now", () => {
  const band = settled({ bottom: 218 });
  const now = { live: true, busy: false, grid: { cols: 120, rows: 40 } };

  it("shows a settled mismatch of the grid the terminal still has", () => {
    expect(fitAttention(band, now)).toBe("unused");
    expect(fitAttention(settled({ cropped: true }), now)).toBe("cropped");
    expect(fitAttention(settled(), now)).toBeNull();
  });

  it("shows nothing while the stream is not live (connecting, reconnecting, ended)", () => {
    expect(fitAttention(band, { ...now, live: false })).toBeNull();
  });

  it("shows nothing while a grid request is in flight", () => {
    expect(fitAttention(band, { ...now, busy: true })).toBeNull();
  });

  it("does not come back between a Fit and its settle: a measure of another grid does not count", () => {
    // The Fit answered (not busy any more) with a new grid; the settle that measures it has not run.
    expect(fitAttention(band, { ...now, grid: { cols: 120, rows: 53 } })).toBeNull();
    expect(fitAttention(band, { ...now, grid: { cols: 150, rows: 40 } })).toBeNull();
    expect(fitAttention(band, { ...now, grid: null })).toBeNull();
    expect(fitAttention(null, now)).toBeNull();
  });
});
