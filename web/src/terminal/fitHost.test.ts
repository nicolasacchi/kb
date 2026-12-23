// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { __resetCellCache } from "./cellProbe";
import { fitHostNow, fitInputs, gridWidth, measureCharBox, referenceCell, scrollbarGutter, writeFitSlack, type CharMeasure } from "./fitHost";
import { cellSpan, fitWindowDims } from "./fitWindow";

afterEach(() => {
  vi.restoreAllMocks();
  __resetCellCache();
  Reflect.deleteProperty(document, "fonts");
});

function hostWith(width: number, height: number, screen?: { w: number; h: number }): HTMLElement {
  const host = document.createElement("div");
  Object.defineProperty(host, "clientWidth", { value: width, configurable: true });
  Object.defineProperty(host, "clientHeight", { value: height, configurable: true });
  if (screen) {
    const el = document.createElement("div");
    el.className = "xterm-screen";
    Object.defineProperty(el, "offsetWidth", { get: () => screen.w, configurable: true });
    Object.defineProperty(el, "offsetHeight", { get: () => screen.h, configurable: true });
    host.appendChild(el);
  }
  return host;
}

// A 0.6 x 1.32 cell, as the probe would measure it.
const probe = () =>
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ width: 1200, height: 132 } as DOMRect);

describe("fitHostNow", () => {
  it("never fits while the host has no width (a closed <details>), and leaves the font alone", () => {
    const term = { options: { fontSize: 14, fontFamily: "monospace" } };
    expect(fitHostNow(term, hostWith(0, 600), { cols: 201, rows: 48 }, { min: 9, max: 20 })).toBeNull();
    expect(term.options.fontSize).toBe(14);
  });

  it("applies the font from the probed cell and reports an uncropped fit", () => {
    probe();
    const term = { options: { fontSize: 10, fontFamily: "monospace" } };
    const r = fitHostNow(term, hostWith(1400, 800, { w: 1300, h: 700 }), { cols: 201, rows: 48 }, { min: 9, max: 20 });
    expect(term.options.fontSize).toBe(11);
    expect(r).toMatchObject({ fontSize: 11, cropped: { x: false, y: false } });
  });

  it("steps down while the rendered screen still overflows, then reports the crop and scrolls", () => {
    probe();
    const term = { options: { fontSize: 14, fontFamily: "monospace" } };
    const host = hostWith(800, 800, { w: 1500, h: 700 });
    const r = fitHostNow(term, host, { cols: 201, rows: 48 }, { min: 9, max: 20 });
    expect(term.options.fontSize).toBe(9);
    expect(r?.cropped).toEqual({ x: true, y: false });
    expect(host.style.overflow).toBe("auto");
  });

  it("an uncropped fit clears the scroll", () => {
    probe();
    const term = { options: { fontSize: 14, fontFamily: "monospace" } };
    const host = hostWith(1400, 800, { w: 1300, h: 700 });
    host.style.overflow = "auto";
    fitHostNow(term, host, { cols: 201, rows: 48 }, { min: 9, max: 20 });
    expect(host.style.overflow).toBe("");
  });
});

describe("fitHostNow in a host as tall as its content", () => {
  // The painted cell height is the probed one rounded DOWN to a whole pixel, and
  // the host has no height of its own: it is exactly as tall as the screen.
  function contentSized(term: { options: { fontSize?: number } }, rows: number) {
    const host = document.createElement("div");
    const screen = document.createElement("div");
    screen.className = "xterm-screen";
    const height = () => rows * Math.floor((term.options.fontSize ?? 14) * 1.32);
    Object.defineProperty(screen, "offsetWidth", { get: () => 400, configurable: true });
    Object.defineProperty(screen, "offsetHeight", { get: height, configurable: true });
    Object.defineProperty(host, "clientWidth", { value: 1400, configurable: true });
    Object.defineProperty(host, "clientHeight", { get: height, configurable: true });
    host.appendChild(screen);
    return host;
  }

  it("a font that already fits is kept: repeated refits do not ratchet it down to the floor", () => {
    probe();
    const term = { options: { fontSize: 14, fontFamily: "monospace" } };
    const host = contentSized(term, 24);
    for (let i = 0; i < 8; i += 1) fitHostNow(term, host, { cols: 80, rows: 24 }, { min: 9, max: 20 });
    expect(term.options.fontSize).toBe(14);
  });

  it("a font that does not fit is still shrunk to the plan", () => {
    probe();
    const term = { options: { fontSize: 20, fontFamily: "monospace" } };
    const host = hostWith(1400, 400, { w: 1000, h: 700 });
    fitHostNow(term, host, { cols: 80, rows: 24 }, { min: 9, max: 20 });
    expect(term.options.fontSize).toBeLessThan(20);
  });
});

describe("fitHostNow: a new situation is planned from scratch (FUTERMPOLISH W3)", () => {
  it("fresh: a larger font that still fits is NOT kept over the plan (a grid that grew needs the smaller font)", () => {
    probe();
    const term = { options: { fontSize: 18, fontFamily: "monospace" } };
    // The screen painted so far fits the host, so the no-ratchet guard would keep 18.
    const host = hostWith(1230, 576, { w: 800, h: 400 });
    const kept = fitHostNow({ options: { ...term.options } }, host, { cols: 201, rows: 48 }, { min: 9, max: 20 });
    expect(kept?.fontSize).toBe(18);
    const fresh = fitHostNow(term, host, { cols: 201, rows: 48 }, { min: 9, max: 20, fresh: true });
    expect(fresh?.fontSize).toBe(9);
    expect(term.options.fontSize).toBe(9);
  });

  it("the font returned is the font applied, also when the step-down loop runs out of passes", () => {
    probe();
    const term = { options: { fontSize: 20, fontFamily: "monospace" } };
    // A screen that never fits: the loop steps down at most four times, and the result is applied.
    const host = hostWith(1230, 576, { w: 99999, h: 99999 });
    const r = fitHostNow(term, host, { cols: 80, rows: 24 }, { min: 9, max: 20, fresh: true });
    expect(term.options.fontSize).toBe(r?.fontSize);
  });
});

/**
 * xterm as a browser shows it under `prefers-reduced-motion` (the app's near-zero transition on
 * every element): a font change writes the screen's inline px size at once, and the laid-out box
 * (`offsetWidth` / `offsetHeight`) follows only with the next frame, here `paint()`.
 */
function laggingXterm(host: HTMLElement, grid: { cols: number; rows: number }, fontSize: number) {
  const screen = document.createElement("div");
  screen.className = "xterm-screen";
  const ask = (f: number): void => {
    screen.style.width = `${grid.cols * Math.round(f * 0.6)}px`;
    screen.style.height = `${grid.rows * Math.round(f * 1.32)}px`;
  };
  let font = fontSize;
  let laid = { w: 0, h: 0 };
  const paint = (): void => {
    laid = { w: parseFloat(screen.style.width), h: parseFloat(screen.style.height) };
  };
  ask(font);
  paint();
  Object.defineProperty(screen, "offsetWidth", { get: () => laid.w, configurable: true });
  Object.defineProperty(screen, "offsetHeight", { get: () => laid.h, configurable: true });
  host.appendChild(screen);
  const term = {
    options: {
      fontFamily: "monospace",
      get fontSize(): number {
        return font;
      },
      set fontSize(f: number) {
        font = f;
        ask(f);
      },
    },
  };
  return { term, screen, paint };
}

describe("a screen whose laid-out box lags the size xterm asked for (reduced motion)", () => {
  const grid = { cols: 120, rows: 40 };
  const bounds = { min: 9, max: 20 };

  it("is fitted by the size asked for: the first pass lands on the font that fits, with no Cropped", () => {
    probe();
    const host = hostWith(862, 606);
    // Painted at the initial 14px: 960x720, larger than the host.
    const x = laggingXterm(host, grid, 14);
    const r = fitHostNow(x.term, host, grid, { ...bounds, fresh: true });
    // Read from the laid-out box, every font it tried met the same 960x720: the floor font and a false Cropped.
    expect(r).toEqual({ fontSize: 11, cropped: { x: false, y: false }, verified: true });
    expect(x.term.options.fontSize).toBe(11);
    expect(host.style.overflow).toBe("");
  });

  it("a real overflow is still Cropped before the frame", () => {
    probe();
    const host = hostWith(500, 606);
    const x = laggingXterm(host, grid, 9);
    const r = fitHostNow(x.term, host, grid, { ...bounds, fresh: true });
    expect(r).toEqual({ fontSize: 9, cropped: { x: true, y: false }, verified: true });
  });

  it("fitInputs cannot be told until layout shows that size, and names it afterwards", () => {
    probe();
    const host = hostWith(862, 606);
    const x = laggingXterm(host, grid, 14);
    const atRest = fitInputs(x.term, host, grid, bounds);
    expect(atRest).not.toBeNull();
    fitHostNow(x.term, host, grid, { ...bounds, fresh: true });
    expect(fitInputs(x.term, host, grid, bounds)).toBeNull();
    x.paint();
    const after = fitInputs(x.term, host, grid, bounds);
    expect(after).not.toBeNull();
    expect(after).not.toBe(atRest);
  });
});

describe("fitHostNow says whether its font was measured (verified)", () => {
  const grid = { cols: 120, rows: 40 };

  it("a screen that keeps its box when the font changes has not answered: unverified", () => {
    probe();
    const term = { options: { fontSize: 14, fontFamily: "monospace" } };
    // A renderer that has not painted: 960x720 whatever font is set.
    const r = fitHostNow(term, hostWith(862, 606, { w: 960, h: 720 }), grid, { min: 9, max: 20, fresh: true });
    expect(r).toEqual({ fontSize: 9, cropped: { x: true, y: true }, verified: false });
  });

  it("the font it found, measured and fitting, is verified", () => {
    probe();
    const term = { options: { fontSize: 11, fontFamily: "monospace" } };
    const r = fitHostNow(term, hostWith(862, 606, { w: 840, h: 560 }), grid, { min: 9, max: 20 });
    expect(r).toEqual({ fontSize: 11, cropped: { x: false, y: false }, verified: true });
  });

  it("a step-down that ran out of steps returns a font it never measured: unverified", () => {
    probe();
    const host = hostWith(862, 606);
    // The painted cells are far wider than the probe promised: four steps are not enough.
    const screen = document.createElement("div");
    screen.className = "xterm-screen";
    const term = { options: { fontSize: 20, fontFamily: "monospace" } };
    Object.defineProperty(screen, "offsetWidth", { get: () => 120 * term.options.fontSize, configurable: true });
    Object.defineProperty(screen, "offsetHeight", { get: () => 40 * term.options.fontSize, configurable: true });
    host.appendChild(screen);
    const r = fitHostNow(term, host, grid, { min: 5, max: 20, fresh: true });
    expect(r).toMatchObject({ fontSize: 7, verified: false });
  });

  it("without a rendered screen nothing was measured: unverified", () => {
    probe();
    const term = { options: { fontSize: 14, fontFamily: "monospace" } };
    expect(fitHostNow(term, hostWith(862, 606), grid, { min: 9, max: 20, fresh: true })?.verified).toBe(false);
  });
});

// The glyph box a browser's canvas reports for the terminal font at whole sizes (scale factor 1).
const canvasChar: CharMeasure = (_family, font) => ({ width: Math.round(font * 0.6), height: Math.round(font * 1.32) });

describe("the plan is raised to the largest font whose rendered grid fits", () => {
  // A grid "Fit to window" sized for this host at the 14px reference font: 107 x 8px, 34 x 18px.
  const grid = { cols: 107, rows: 34 };
  const bounds = { min: 9, max: 20 };

  it("the font's fractional cell alone stops a size short; the predicted cell reaches the reference font", () => {
    probe();
    const short = laggingXterm(hostWith(862, 614), grid, 11);
    const a = fitHostNow(short.term, short.screen.parentElement as HTMLElement, grid, { ...bounds, fresh: true });
    // 862 / (107 * 0.6) = 13.4: the estimate says 13, though 14 renders 856 x 612.
    expect(a?.fontSize).toBe(13);
    const x = laggingXterm(hostWith(862, 614), grid, 11);
    const host = x.screen.parentElement as HTMLElement;
    const b = fitHostNow(x.term, host, grid, { ...bounds, fresh: true, measureChar: canvasChar });
    expect(b).toEqual({ fontSize: 14, cropped: { x: false, y: false }, verified: true });
    x.paint();
    writeFitSlack(host);
    expect(host.getAttribute("data-kb-term-slack")).toBe("6x2");
  });

  it("stops at the first size that would not fit, on either axis", () => {
    probe();
    // One row too many for 14px (35 x 18 = 630 > 614): 13px (17px rows) is the largest that shows the grid.
    const tall = { cols: 107, rows: 35 };
    const x = laggingXterm(hostWith(862, 614), tall, 11);
    const r = fitHostNow(x.term, x.screen.parentElement as HTMLElement, tall, { ...bounds, fresh: true, measureChar: canvasChar });
    expect(r).toMatchObject({ fontSize: 13, cropped: { x: false, y: false } });
  });

  it("a prediction that overshoots is corrected by the measuring loop", () => {
    probe();
    // The canvas claims a 7.4px glyph at 15px; the screen xterm renders is 9px per cell.
    const optimist: CharMeasure = (_family, font) => ({ width: font === 15 ? 7.4 : Math.round(font * 0.6), height: Math.round(font * 1.32) - 2 });
    const x = laggingXterm(hostWith(862, 614), grid, 11);
    const r = fitHostNow(x.term, x.screen.parentElement as HTMLElement, grid, { ...bounds, fresh: true, measureChar: optimist });
    expect(r).toEqual({ fontSize: 14, cropped: { x: false, y: false }, verified: true });
  });

  it("where the canvas cannot be read nothing is predicted (jsdom has no OffscreenCanvas)", () => {
    expect(measureCharBox("monospace", 14)).toBeNull();
  });
});

describe("the scrollbar gutter: the grid may take the host's width minus xterm's own scrollbar", () => {
  const bounds = { min: 9, max: 20 };
  /** xterm's vertical scrollbar as it renders it: an overlay whose width it writes inline. */
  function scrollbar(host: HTMLElement, width: number): void {
    const wrap = document.createElement("div");
    wrap.className = "xterm-scrollable-element";
    const bar = document.createElement("div");
    bar.className = "invisible scrollbar vertical";
    bar.style.width = `${width}px`;
    wrap.appendChild(bar);
    host.appendChild(wrap);
  }

  it("is the width xterm rendered, else the one its options ask for, and none for a terminal without scrollback", () => {
    const host = hostWith(862, 614);
    const options = { fontSize: 14, fontFamily: "monospace" };
    expect(scrollbarGutter({ options }, host)).toBe(0);
    expect(gridWidth({ options }, host)).toBe(862);
    expect(scrollbarGutter({ options: { ...options, overviewRuler: { width: 10 } } }, host)).toBe(10);
    scrollbar(host, 14);
    expect(scrollbarGutter({ options }, host)).toBe(14);
    expect(gridWidth({ options }, host)).toBe(848);
    expect(scrollbarGutter({ options: { ...options, scrollback: 0 } }, host)).toBe(0);
  });

  it("the font is the largest whose grid leaves the gutter free", () => {
    probe();
    // 107 columns are 856 px at 14px and at 13px: inside the 862 px host, but over the 848 px beside a 14 px scrollbar.
    const grid = { cols: 107, rows: 34 };
    const x = laggingXterm(hostWith(862, 614), grid, 11);
    const host = x.screen.parentElement as HTMLElement;
    scrollbar(host, 14);
    const r = fitHostNow(x.term, host, grid, { ...bounds, fresh: true, measureChar: canvasChar });
    // 12px: 107 x 7 = 749.
    expect(r).toEqual({ fontSize: 12, cropped: { x: false, y: false }, verified: true });
    expect(host.style.getPropertyValue("--kb-term-gutter")).toBe("14px");
  });

  it("a grid planned on that width lands on the reference font: the gutter and under one cell are left beside it", () => {
    probe();
    const host = hostWith(862, 614);
    scrollbar(host, 14);
    const first = laggingXterm(host, { cols: 120, rows: 40 }, 11);
    const dims = fitWindowDims({ width: gridWidth(first.term, host), height: 614, cellW: 0.6, cellH: 1.32, cell: { w: 8, h: 18, dpr: 1 } });
    expect(dims).toEqual({ cols: 106, rows: 34 });
    first.screen.remove();
    const x = laggingXterm(host, dims!, 11);
    const r = fitHostNow(x.term, host, dims!, { ...bounds, fresh: true, measureChar: canvasChar });
    expect(r).toEqual({ fontSize: 14, cropped: { x: false, y: false }, verified: true });
    x.paint();
    writeFitSlack(host);
    // 862 - 106 x 8 = 14: the whole gutter, and no part of a cell.
    expect(host.getAttribute("data-kb-term-slack")).toBe("14x2");
  });

  it("at the font floor a grid inside the host is not Cropped, and the gutter is only what it leaves", () => {
    probe();
    // 120 columns at the 9px floor are 600 px: inside the 608 px host, 8 px short of a whole gutter.
    const grid = { cols: 120, rows: 20 };
    const x = laggingXterm(hostWith(608, 614), grid, 9);
    const host = x.screen.parentElement as HTMLElement;
    scrollbar(host, 14);
    const r = fitHostNow(x.term, host, grid, { ...bounds, fresh: true, measureChar: canvasChar });
    expect(r).toMatchObject({ fontSize: 9, cropped: { x: false, y: false } });
    expect(host.style.overflow).toBe("");
    expect(host.style.getPropertyValue("--kb-term-gutter")).toBe("8px");
  });

  it("fitInputs names the gutter: a scrollbar that xterm renders later is another state", () => {
    probe();
    const term = { options: { fontSize: 12, fontFamily: "monospace" } };
    const grid = { cols: 80, rows: 24 };
    const host = hostWith(1230, 576, { w: 560, h: 408 });
    const before = fitInputs(term, host, grid, bounds);
    scrollbar(host, 14);
    expect(fitInputs(term, host, grid, bounds)).not.toBe(before);
  });
});

describe("referenceCell: the cell 'Fit to window' plans the grid from", () => {
  function rendered(font: number, cols: number, rows: number, screen: { w: number; h: number }) {
    const host = hostWith(1230, 700);
    const el = document.createElement("div");
    el.className = "xterm-screen";
    el.style.width = `${screen.w}px`;
    el.style.height = `${screen.h}px`;
    host.appendChild(el);
    return { host, term: { options: { fontSize: font, fontFamily: "monospace" }, cols, rows } };
  }

  it("is measured from the screen when the terminal is rendered at the reference font", () => {
    const x = rendered(14, 107, 34, { w: 856, h: 612 });
    // The prediction is not consulted: the measured cell wins.
    const wrong: CharMeasure = () => ({ width: 99, height: 99 });
    expect(referenceCell(x.term, x.host, { measureChar: wrong })).toEqual({ w: 8, h: 18, dpr: 1 });
  });

  it("at another font it is the predicted cell", () => {
    const x = rendered(11, 120, 40, { w: 840, h: 560 });
    expect(referenceCell(x.term, x.host, { measureChar: canvasChar })).toEqual({ w: 8, h: 18, dpr: 1 });
  });

  it("is in device pixels: at scale 1.5 the measured 8 x 18 CSS px cell is 12 x 27", () => {
    const view = document.defaultView;
    if (!view) throw new Error("jsdom document without a window");
    const original = Object.getOwnPropertyDescriptor(view, "devicePixelRatio");
    Object.defineProperty(view, "devicePixelRatio", { value: 1.5, configurable: true });
    try {
      const x = rendered(14, 107, 34, { w: 856, h: 612 });
      expect(referenceCell(x.term, x.host)).toEqual({ w: 12, h: 27, dpr: 1.5 });
      // Predicted from the glyph box, the same cell.
      const y = rendered(11, 120, 40, { w: 800, h: 560 });
      expect(referenceCell(y.term, y.host, { measureChar: canvasChar })).toEqual({ w: 12, h: 27, dpr: 1.5 });
    } finally {
      if (original) Object.defineProperty(view, "devicePixelRatio", original);
      else Reflect.deleteProperty(view, "devicePixelRatio");
    }
  });

  /** The same, drawn by the DOM renderer (its row container is in the host). */
  function renderedDom(font: number, cols: number, rows: number, screen: { w: number; h: number }) {
    const x = rendered(font, cols, rows, screen);
    const rowsEl = document.createElement("div");
    rowsEl.className = "xterm-rows";
    x.host.appendChild(rowsEl);
    return x;
  }
  // An 8.4 px advance, as the DOM renderer keeps it (0.6 x 1.32 of the font).
  const fractional: CharMeasure = (_family, font) => ({ width: font * 0.6, height: font * 1.32 });

  it("DOM renderer: the predicted cell, not the one read off the rounded screen (21 columns, a 603 px host: 71 columns, not 72)", () => {
    // 21 x 8.4 = 176.4 px, laid out as 176: read off the screen the cell is 8.381 px and 72 columns seem to fit 603 px (they need 605).
    const x = renderedDom(14, 21, 10, { w: 176, h: 190 });
    const cell = referenceCell(x.term, x.host, { measureChar: fractional });
    expect(cell).toEqual({ w: 8.4, h: 19, dpr: 1 });
    const dims = fitWindowDims({ width: 603, height: 400, cellW: 0.6, cellH: 1.32, cell: cell! });
    expect(dims!.cols).toBe(71);
    expect(cellSpan(dims!.cols, 8.4, 1)).toBeLessThanOrEqual(603);
    expect(cellSpan(dims!.cols + 1, 8.4, 1)).toBeGreaterThan(603);
  });

  it("DOM renderer: no plan needs more than the host and less than one cell is left, whatever grid is on screen", () => {
    for (let cols = 20; cols <= 240; cols += 7) {
      const x = renderedDom(14, cols, 10, { w: Math.round(cols * 8.4), h: 190 });
      const cell = referenceCell(x.term, x.host, { measureChar: fractional })!;
      for (let host = 300; host <= 2200; host += 13) {
        const n = fitWindowDims({ width: host, height: 400, cellW: 0.6, cellH: 1.32, cell })!.cols;
        const need = cellSpan(n, 8.4, 1);
        if (need > host || host - need >= 9) throw new Error(`${cols} columns on screen, host ${host}: planned ${n}, which need ${need}`);
      }
    }
  });

  it("DOM renderer with nothing to predict from: the measured width, widened by the screen's rounding, so the plan still never needs more than the host", () => {
    const x = renderedDom(14, 21, 10, { w: 176, h: 190 });
    const cell = referenceCell(x.term, x.host);
    expect(cell!.w).toBeCloseTo(176.5 / 21, 10);
    expect(cell!.h).toBe(19);
    for (let cols = 20; cols <= 240; cols += 7) {
      const y = renderedDom(14, cols, 10, { w: Math.round(cols * 8.4), h: 190 });
      const measured = referenceCell(y.term, y.host)!;
      for (let host = 300; host <= 2200; host += 13) {
        const n = fitWindowDims({ width: host, height: 400, cellW: 0.6, cellH: 1.32, cell: measured })!.cols;
        if (cellSpan(n, 8.4, 1) > host) throw new Error(`${cols} columns on screen, host ${host}: planned ${n}`);
      }
    }
  });

  it("DOM renderer at another font with nothing to predict from: null", () => {
    const x = renderedDom(11, 120, 40, { w: 840, h: 560 });
    expect(referenceCell(x.term, x.host)).toBeNull();
  });

  it("is null when the cell can be neither measured nor predicted", () => {
    const x = rendered(11, 120, 40, { w: 840, h: 560 });
    expect(referenceCell(x.term, x.host)).toBeNull();
  });
});

describe("writeFitSlack (data-kb-term-slack)", () => {
  it("is the host box minus the screen box, right x bottom, in whole px", () => {
    const host = hostWith(862, 614, { w: 856, h: 612 });
    writeFitSlack(host);
    expect(host.getAttribute("data-kb-term-slack")).toBe("6x2");
  });

  it("is negative on a cropped axis", () => {
    const host = hostWith(862, 614, { w: 1005, h: 576 });
    writeFitSlack(host);
    expect(host.getAttribute("data-kb-term-slack")).toBe("-143x38");
  });

  it("is removed while nothing is rendered", () => {
    const host = hostWith(862, 614, { w: 856, h: 612 });
    writeFitSlack(host);
    host.querySelector(".xterm-screen")?.remove();
    writeFitSlack(host);
    expect(host.hasAttribute("data-kb-term-slack")).toBe(false);
  });
});

describe("the cell probe is not repeated for every fit", () => {
  it("repeated fits of one family measure the cell once, and decide what a first fit decides", () => {
    const box = probe();
    const grid = { cols: 201, rows: 48 };
    const first = fitHostNow({ options: { fontSize: 10, fontFamily: "monospace" } }, hostWith(1400, 800, { w: 1300, h: 700 }), grid, { min: 9, max: 20 });
    for (let i = 0; i < 6; i += 1) {
      const term = { options: { fontSize: 10, fontFamily: "monospace" } };
      expect(fitHostNow(term, hostWith(1400, 800, { w: 1300, h: 700 }), grid, { min: 9, max: 20 })).toEqual(first);
    }
    expect(box).toHaveBeenCalledTimes(1);
  });

  it("a face that arrives (loadingdone) is measured again: the next fit plans from the new cell", () => {
    const fonts = Object.assign(new EventTarget(), { status: "loaded" });
    Object.defineProperty(document, "fonts", { value: fonts, configurable: true });
    // The stand-in face is wider: 0.7 per px, so 201 columns plan a smaller font.
    const box = vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ width: 1400, height: 132 } as DOMRect);
    const grid = { cols: 201, rows: 48 };
    const fit = (): number | undefined =>
      fitHostNow({ options: { fontSize: 9, fontFamily: "monospace" } }, hostWith(1700, 900, { w: 1300, h: 700 }), grid, { min: 9, max: 20, fresh: true })
        ?.fontSize;
    expect(fit()).toBe(12);
    box.mockReturnValue({ width: 1200, height: 132 } as DOMRect);
    expect(fit()).toBe(12);
    fonts.dispatchEvent(new Event("loadingdone"));
    expect(fit()).toBe(14);
  });
});

describe("fitInputs: everything a pass reads", () => {
  const grid = { cols: 80, rows: 24 };
  const bounds = { min: 9, max: 20 };
  const term = (fontSize: number, fontFamily = "monospace") => ({ options: { fontSize, fontFamily } });

  it("answers the same for the same state, without measuring the cell again", () => {
    const box = probe();
    const a = fitInputs(term(12), hostWith(1230, 576, { w: 560, h: 408 }), grid, bounds);
    const b = fitInputs(term(12), hostWith(1230, 576, { w: 560, h: 408 }), grid, bounds);
    expect(b).toBe(a);
    expect(box).toHaveBeenCalledTimes(1);
  });

  it("answers differently when the box, the grid, the bounds, the font, the family or the rendered screen differ", () => {
    probe();
    const base = fitInputs(term(12), hostWith(1230, 576, { w: 560, h: 408 }), grid, bounds);
    const others = [
      fitInputs(term(12), hostWith(1231, 576, { w: 560, h: 408 }), grid, bounds),
      fitInputs(term(12), hostWith(1230, 577, { w: 560, h: 408 }), grid, bounds),
      fitInputs(term(12), hostWith(1230, 576, { w: 560, h: 408 }), { cols: 81, rows: 24 }, bounds),
      fitInputs(term(12), hostWith(1230, 576, { w: 560, h: 408 }), { cols: 80, rows: 25 }, bounds),
      fitInputs(term(12), hostWith(1230, 576, { w: 560, h: 408 }), grid, { min: 8, max: 28 }),
      fitInputs(term(13), hostWith(1230, 576, { w: 560, h: 408 }), grid, bounds),
      fitInputs(term(12, "serif"), hostWith(1230, 576, { w: 560, h: 408 }), grid, bounds),
      fitInputs(term(12), hostWith(1230, 576, { w: 561, h: 408 }), grid, bounds),
      fitInputs(term(12), hostWith(1230, 576, { w: 560, h: 409 }), grid, bounds),
      fitInputs(term(12), hostWith(1230, 576), grid, bounds),
    ];
    expect(new Set([base, ...others]).size).toBe(others.length + 1);
  });

  it("answers differently once the same family measures another cell (its webfont arrived)", () => {
    const fonts = Object.assign(new EventTarget(), { status: "loaded" });
    Object.defineProperty(document, "fonts", { value: fonts, configurable: true });
    const box = vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ width: 1400, height: 132 } as DOMRect);
    const host = hostWith(1230, 576, { w: 560, h: 408 });
    const before = fitInputs(term(12), host, grid, bounds);
    box.mockReturnValue({ width: 1200, height: 132 } as DOMRect);
    fonts.dispatchEvent(new Event("loadingdone"));
    expect(fitInputs(term(12), host, grid, bounds)).not.toBe(before);
  });

  it("a host that cannot be fitted reads nothing: no probe, one answer", () => {
    const box = probe();
    expect(fitInputs(term(12), hostWith(0, 600), grid, bounds)).toBe(fitInputs(term(14), hostWith(0, 300), grid, bounds));
    expect(box).not.toHaveBeenCalled();
  });
});

describe("fitHostNow: a stray child of the screen never decides the fit (FUTERMFONT)", () => {
  // xterm parks its helper textarea inside `.xterm-screen` at the old cursor
  // row; the screen's scroll extent then reaches below its own box.
  function withStrayTextarea(screenW: number, screenH: number, strayBottom: number): HTMLElement {
    const host = hostWith(1230, 548, { w: screenW, h: screenH });
    const screen = host.querySelector(".xterm-screen") as HTMLElement;
    Object.defineProperty(screen, "scrollWidth", { get: () => screenW, configurable: true });
    Object.defineProperty(screen, "scrollHeight", { get: () => Math.max(screenH, strayBottom), configurable: true });
    Object.defineProperty(host, "scrollHeight", { get: () => Math.max(548, strayBottom), configurable: true });
    return host;
  }

  it("a screen that fits is not Cropped and equals the fresh compute, however far the textarea sits below it", () => {
    probe();
    const grid = { cols: 80, rows: 24 };
    const clean = { options: { fontSize: 9, fontFamily: "monospace" } };
    const want = fitHostNow(clean, withStrayTextarea(560, 408, 0), grid, { min: 9, max: 20, fresh: true });
    const term = { options: { fontSize: 9, fontFamily: "monospace" } };
    const got = fitHostNow(term, withStrayTextarea(560, 408, 576), grid, { min: 9, max: 20, fresh: true });
    expect(got).toEqual(want);
    expect(got?.cropped).toEqual({ x: false, y: false });
    expect(got?.fontSize).toBeGreaterThan(9);
  });

  it("a TRUE overflow is still Cropped when a stray child also sits below the screen", () => {
    probe();
    const term = { options: { fontSize: 9, fontFamily: "monospace" } };
    const r = fitHostNow(term, withStrayTextarea(560, 700, 900), { cols: 80, rows: 24 }, { min: 9, max: 20, fresh: true });
    expect(r?.cropped).toEqual({ x: false, y: true });
  });

  it("a refit (fresh false) with a stray child decides like one without it", () => {
    probe();
    const grid = { cols: 80, rows: 24 };
    const clean = { options: { fontSize: 9, fontFamily: "monospace" } };
    const want = fitHostNow(clean, withStrayTextarea(560, 408, 0), grid, { min: 9, max: 20, fresh: false });
    const term = { options: { fontSize: 9, fontFamily: "monospace" } };
    const got = fitHostNow(term, withStrayTextarea(560, 408, 576), grid, { min: 9, max: 20, fresh: false });
    expect(got).toEqual(want);
    expect(got?.cropped).toEqual({ x: false, y: false });
  });
});
