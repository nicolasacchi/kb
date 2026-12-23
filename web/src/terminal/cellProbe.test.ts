// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { __resetCellCache, FALLBACK_CELL, measureCellRatio } from "./cellProbe";

afterEach(() => {
  vi.restoreAllMocks();
  __resetCellCache();
  Reflect.deleteProperty(document, "fonts");
});

/** The probe's box: 20 chars at 100px, so `w` per px is `width / 2000`. */
function probeBox(width: number, height: number) {
  return vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ width, height } as DOMRect);
}

/** A FontFaceSet as far as the probe reads it: `status` and the `loadingdone` event. */
function fakeFonts(status: "loaded" | "loading") {
  const fonts = Object.assign(new EventTarget(), { status });
  Object.defineProperty(document, "fonts", { value: fonts, configurable: true });
  return fonts;
}

describe("measureCellRatio", () => {
  it("answers per px of font size from the probe's box, in the requested family", () => {
    let family = "";
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      family = this.style.fontFamily;
      // 20 chars at 100px: 1200 wide (0.6 per px), 132 tall (1.32 per px).
      return { width: 1200, height: 132 } as DOMRect;
    });
    const r = measureCellRatio(document, '"JetBrains Mono", monospace');
    expect(r.cellW).toBeCloseTo(0.6, 5);
    expect(r.cellH).toBeCloseTo(1.32, 5);
    expect(family).toContain("JetBrains Mono");
  });

  it("removes its probe and answers the fallback when nothing can be measured", () => {
    const before = document.body.childElementCount;
    // jsdom lays nothing out: a zero box.
    expect(measureCellRatio(document, "monospace")).toEqual(FALLBACK_CELL);
    expect(document.body.childElementCount).toBe(before);
  });
});

describe("measureCellRatio keeps what it measured", () => {
  it("probes once for repeated measurements of one family, and once more for another family", () => {
    const box = probeBox(1200, 132);
    const first = measureCellRatio(document, "monospace");
    for (let i = 0; i < 5; i += 1) expect(measureCellRatio(document, "monospace")).toEqual(first);
    expect(box).toHaveBeenCalledTimes(1);
    measureCellRatio(document, '"JetBrains Mono", monospace');
    expect(box).toHaveBeenCalledTimes(2);
  });

  it("a loadingdone of the document's fonts drops the kept answer: the next call measures the new face", () => {
    const fonts = fakeFonts("loaded");
    const box = probeBox(1000, 120);
    expect(measureCellRatio(document, "monospace").cellW).toBeCloseTo(0.5, 5);
    box.mockReturnValue({ width: 1200, height: 132 } as DOMRect);
    // Still the kept answer: nothing said a face arrived.
    expect(measureCellRatio(document, "monospace").cellW).toBeCloseTo(0.5, 5);
    fonts.dispatchEvent(new Event("loadingdone"));
    const after = measureCellRatio(document, "monospace");
    expect(after.cellW).toBeCloseTo(0.6, 5);
    expect(after.cellH).toBeCloseTo(1.32, 5);
    expect(box).toHaveBeenCalledTimes(2);
  });

  it("keeps nothing while a face is loading: every call measures what is painted now", () => {
    const fonts = fakeFonts("loading");
    const box = probeBox(1000, 120);
    expect(measureCellRatio(document, "monospace").cellW).toBeCloseTo(0.5, 5);
    // The webfont replaces the stand-in face.
    box.mockReturnValue({ width: 1200, height: 132 } as DOMRect);
    expect(measureCellRatio(document, "monospace").cellW).toBeCloseTo(0.6, 5);
    fonts.status = "loaded";
    measureCellRatio(document, "monospace");
    measureCellRatio(document, "monospace");
    expect(box).toHaveBeenCalledTimes(3);
  });

  it("never keeps the fallback: a tree that could not be measured is measured again", () => {
    const box = vi.spyOn(Element.prototype, "getBoundingClientRect");
    expect(measureCellRatio(document, "monospace")).toEqual(FALLBACK_CELL);
    box.mockReturnValue({ width: 1200, height: 132 } as DOMRect);
    expect(measureCellRatio(document, "monospace").cellW).toBeCloseTo(0.6, 5);
  });

  it("measures again at another device pixel ratio (browser zoom rounds glyphs differently)", () => {
    const view = document.defaultView;
    if (!view) throw new Error("jsdom document without a window");
    const original = Object.getOwnPropertyDescriptor(view, "devicePixelRatio");
    const box = probeBox(1200, 132);
    measureCellRatio(document, "monospace");
    Object.defineProperty(view, "devicePixelRatio", { value: 1.25, configurable: true });
    try {
      box.mockReturnValue({ width: 1210, height: 130 } as DOMRect);
      expect(measureCellRatio(document, "monospace").cellW).toBeCloseTo(0.605, 5);
      expect(box).toHaveBeenCalledTimes(2);
    } finally {
      if (original) Object.defineProperty(view, "devicePixelRatio", original);
      else Reflect.deleteProperty(view, "devicePixelRatio");
    }
  });
});
