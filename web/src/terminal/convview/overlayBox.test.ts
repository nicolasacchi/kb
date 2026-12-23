import { describe, expect, it } from "vitest";
import { overlayBox } from "./overlayBox";

const rect = (top: number, height: number) => ({ top, height });

describe("overlayBox", () => {
  it("width-bound grid: slack below the screen, the view ends at the strip's top, not the pane bottom", () => {
    // 24 rows of 20 px; the pane is taller than the screen.
    const b = overlayBox({ paneRect: rect(0, 700), screenRect: rect(0, 480), rows: 24, stripRows: 8, minViewPx: 100 });
    expect(b).toEqual({ height: 320 });
  });

  it("height-bound grid: slack above (screen offset from the pane top) is part of the height", () => {
    const b = overlayBox({ paneRect: rect(100, 480), screenRect: rect(130, 450), rows: 30, stripRows: 8, minViewPx: 100 });
    // cell 15: 30 + (30 - 8) * 15
    expect(b).toEqual({ height: 360 });
  });

  it("caps the strip at containerH - minViewPx", () => {
    const b = overlayBox({ paneRect: rect(0, 240), screenRect: rect(0, 240), rows: 24, stripRows: 20, minViewPx: 100 });
    expect(b).toEqual({ height: 100 });
  });

  it("returns null when the pane cannot hold minViewPx", () => {
    expect(overlayBox({ paneRect: rect(0, 90), screenRect: rect(0, 90), rows: 24, stripRows: 6, minViewPx: 100 })).toBeNull();
  });

  it("returns null when the required floor leaves less than minViewPx, not when it leaves exactly that", () => {
    const i = { paneRect: rect(0, 240), screenRect: rect(0, 240), rows: 24, stripRows: 14, minViewPx: 100 };
    expect(overlayBox({ ...i, floorRows: 14 })).toEqual({ height: 100 });
    expect(overlayBox({ ...i, stripRows: 15, floorRows: 15 })).toBeNull();
  });

  it("returns null when the screen ends so far above the pane's bottom that less than minViewPx is left over the strip", () => {
    const i = { paneRect: rect(0, 400), rows: 24, stripRows: 14, floorRows: 14, minViewPx: 100 };
    expect(overlayBox({ ...i, screenRect: rect(0, 240) })).toEqual({ height: 100 });
    expect(overlayBox({ ...i, screenRect: rect(-1, 240) })).toBeNull();
  });

  it("returns null for an unmeasured screen", () => {
    expect(overlayBox({ paneRect: rect(0, 500), screenRect: rect(0, 0), rows: 24, stripRows: 8, minViewPx: 100 })).toBeNull();
  });
});
