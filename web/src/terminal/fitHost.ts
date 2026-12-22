// FUTERMFIT — fit the live xterm into its host by fontSize only (never CSS
// `transform`/`zoom`, xterm issue 6023). The pure choice is `computeFit`; this
// module is the DOM half: measure the host, apply, then VERIFY against the
// rendered `.xterm-screen` (cell sizes are not linear in the font size) and
// step down at most 4 times.
//
// FUTERMFONT: the grid is measured by the screen's own BOX, never by its
// scroll extent. xterm nests its helper textarea (and the composition view)
// INSIDE `.xterm-screen` and parks the textarea at the cursor row of the last
// grid it synced; after a grid shrink from another client that row lies below
// the new, smaller screen, `scrollHeight` reports it, and the fit read "does
// not fit": a too-small font and a false Cropped that only a reload repaired.
//
// The box is the one xterm ASKED for (the px size it writes to the screen's
// inline style in the same call that changes the font), not the one layout
// shows at this instant. Under `prefers-reduced-motion` the app gives every
// element a near-zero transition, so a new width/height reaches
// `offsetWidth`/`offsetHeight` only with the next animation frame: a pass that
// read the laid-out box tried its fonts against the PREVIOUS screen, stepped
// down to the floor and reported Cropped for a grid that fits, and a
// verification that ran before that frame (a busy main thread) confirmed it.
// Without an inline size (not rendered yet) the laid-out box is all there is.
//
// A pass forces layout several times (the cell probe, then every font it
// tries), so the fitter leaves out one that could not decide anything new. Two
// things here say when a pass may be trusted that far:
//   * `HostFit.verified`: the font returned was measured against a screen that
//     answered it (false: no screen, a screen that kept its box when the font
//     changed, a last step that was never measured);
//   * `fitInputs`: everything `fitHostNow` reads, or null while layout has not
//     caught up with the box xterm asked for (the host may still move).
//
// The plan (`computeFit`) starts from the font's fractional cell, but xterm
// renders whole device pixels, usually a smaller cell, so that plan can stop a
// size short of the largest font at which the grid shows. Where the cell can
// be predicted (`measureCharBox` reads the glyph box the way xterm's own
// measure does, `renderedCell` mirrors its rounding) the plan is raised to the
// largest font whose predicted screen still fits; the measuring loop below
// stays the judge. A grid taken by "Fit to window" at the terminal's text size is
// planned from that same cell (`referenceCell`), so the fit lands on it.
//
// The width the grid may take is the host's minus the gutter of xterm's own
// vertical scrollbar (`scrollbarGutter`, `gridWidth`): the scrollbar is an
// overlay at the right edge of xterm's box, so without a gutter it covers the
// last columns whenever it shows. The font plan and "Fit to window" both read
// that width, and the gutter is handed to CSS as `--kb-term-gutter` on the
// host, where it widens xterm's box past the screen (terminal.css).

import { computeFit, type FitResult } from "./fit";
import { measureCellRatio } from "./cellProbe";
import { cellSpan, renderedCell, type CellRenderer, type CharBox, type DeviceCell } from "./fitWindow";
import { TERM_FONT_DEFAULT } from "./termFont";

export interface FitTerm {
  options: {
    fontSize?: number;
    fontFamily?: string;
    lineHeight?: number;
    letterSpacing?: number;
    scrollback?: number;
    overviewRuler?: { width?: number };
  };
  /** The grid xterm renders now (absent on a fake that has none). */
  cols?: number;
  rows?: number;
}

/** One glyph's box at `font` px, as xterm's `CharSizeService` reads it; null when it cannot be read. */
export type CharMeasure = (family: string, font: number) => CharBox | null;

export interface HostFitOptions {
  min: number;
  max: number;
  /**
   * The grid or the box changed since the last fit: plan from scratch. The
   * no-ratchet guard below applies only to a REFIT of the same grid in the same
   * box, never to a new situation (a kept font from an older grid would block
   * growth after the grid shrank).
   */
  fresh?: boolean;
  /** Test seam: the document that owns the probe. */
  doc?: Document;
  /** Test seam: the glyph box at a font size (default: `measureCharBox`). */
  measureChar?: CharMeasure;
}

export interface HostFit extends FitResult {
  /** The font returned was measured against a screen that answered it. */
  verified: boolean;
}

interface ScreenBox {
  w: number;
  h: number;
  /** Layout shows the box xterm asked for. */
  laidOut: boolean;
}

function screenBox(screen: HTMLElement): ScreenBox {
  const w = screen.offsetWidth;
  const h = screen.offsetHeight;
  const { width, height } = screen.style;
  if (!width.endsWith("px") || !height.endsWith("px")) return { w, h, laidOut: true };
  const askedW = parseFloat(width);
  const askedH = parseFloat(height);
  if (!(askedW > 0) || !(askedH > 0)) return { w, h, laidOut: true };
  return { w: askedW, h: askedH, laidOut: Math.abs(askedW - w) < 1 && Math.abs(askedH - h) < 1 };
}

let charCtx: OffscreenCanvasRenderingContext2D | null | undefined;

/**
 * The glyph box xterm measures at `font` px: the advance of "W" and the font's
 * bounding box on a 2D canvas (its `TextMetricsMeasureStrategy`). Null where
 * that canvas API is missing (xterm then measures a DOM element instead, and
 * nothing is predicted). Not kept: reading it costs no layout.
 */
export function measureCharBox(family: string, font: number): CharBox | null {
  if (charCtx === undefined) {
    try {
      charCtx = typeof OffscreenCanvas === "function" ? new OffscreenCanvas(100, 100).getContext("2d") : null;
    } catch {
      charCtx = null;
    }
  }
  if (!charCtx) return null;
  charCtx.font = `${font}px ${family}`;
  const m = charCtx.measureText("W");
  const width = m.width;
  const height = m.fontBoundingBoxAscent + m.fontBoundingBoxDescent;
  return width > 0 && height > 0 ? { width, height } : null;
}

/**
 * The width of xterm's own vertical scrollbar, in CSS px: the one it rendered
 * (the size it wrote on the element), else the one its options ask for. Zero
 * for a terminal that keeps no scrollback (it has nothing to scroll, as in
 * xterm's fit addon) and while neither is known.
 */
export function scrollbarGutter(term: FitTerm, host: HTMLElement): number {
  if (term.options.scrollback === 0) return 0;
  const bar = host.querySelector<HTMLElement>(".xterm-scrollable-element > .scrollbar.vertical");
  const width = bar ? parseFloat(bar.style.width) || bar.offsetWidth : (term.options.overviewRuler?.width ?? 0);
  return width > 0 ? width : 0;
}

/** The width the grid may take in `host`: its client width minus the scrollbar gutter. */
export function gridWidth(term: FitTerm, host: HTMLElement): number {
  return Math.max(1, host.clientWidth - scrollbarGutter(term, host));
}

/** The DOM renderer owns a `.xterm-rows` element; the WebGL renderer removes it. */
function rendererOf(host: HTMLElement): CellRenderer {
  return host.querySelector(".xterm-rows") ? "dom" : "webgl";
}

function dprOf(doc: Document): number {
  return doc.defaultView?.devicePixelRatio ?? 1;
}

/** The cell xterm will render at `font` px in this host, in device px; null when it cannot be predicted. */
function predictCell(term: FitTerm, host: HTMLElement, font: number, opts: Pick<HostFitOptions, "doc" | "measureChar">): DeviceCell | null {
  const char = (opts.measureChar ?? measureCharBox)(term.options.fontFamily || "monospace", font);
  if (!char) return null;
  return renderedCell(char, {
    dpr: dprOf(opts.doc ?? document),
    lineHeight: term.options.lineHeight,
    letterSpacing: term.options.letterSpacing,
    renderer: rendererOf(host),
  });
}

/**
 * The cell of this terminal at `font` px (the text size a grid is planned at;
 * the default size when absent), for "Fit to window". Null
 * when it cannot be told (the caller plans from the font's fractional cell then).
 *
 * WebGL cells are whole device pixels, so the one on screen (the screen's box
 * over its grid, rounded) is exact whenever the terminal is rendered at that
 * font; else the predicted one. The DOM renderer's cell width is fractional and
 * the screen's width is rounded, so a width read off a narrow screen is wrong by
 * up to half a CSS pixel over its own columns, which is more than a pixel over
 * a wider plan: there the predicted cell (the renderer's own arithmetic, no
 * rounding) is the one used, and the measured width only when nothing can be
 * predicted, widened by that half pixel so a plan never needs more than the host.
 */
export function referenceCell(
  term: FitTerm,
  host: HTMLElement,
  opts: Pick<HostFitOptions, "doc" | "measureChar"> = {},
  font: number = TERM_FONT_DEFAULT,
): (DeviceCell & { dpr: number }) | null {
  const dpr = dprOf(opts.doc ?? document);
  const screen = host.querySelector<HTMLElement>(".xterm-screen");
  const cols = term.cols ?? 0;
  const rows = term.rows ?? 0;
  const dom = rendererOf(host) === "dom";
  const predicted = (): (DeviceCell & { dpr: number }) | null => {
    const cell = predictCell(term, host, font, opts);
    return cell ? { ...cell, dpr } : null;
  };
  if (dom) {
    const cell = predicted();
    if (cell) return cell;
  }
  if (screen && term.options.fontSize === font && cols > 0 && rows > 0) {
    const box = screenBox(screen);
    if (box.w > 0 && box.h > 0) {
      const h = Math.round((box.h * dpr) / rows);
      return dom ? { w: ((box.w + 0.5) * dpr) / cols, h, dpr } : { w: Math.round((box.w * dpr) / cols), h, dpr };
    }
  }
  return dom ? null : predicted();
}

/**
 * `data-kb-term-slack="<right>x<bottom>"` on the host: the host's client box
 * minus the screen's box, in whole CSS px (negative on a cropped axis). The
 * right number includes the scrollbar gutter. Removed while there is no
 * rendered screen. Written after every settled fit, for probes and browser tests.
 */
export function writeFitSlack(host: HTMLElement): void {
  const screen = host.querySelector<HTMLElement>(".xterm-screen");
  if (!screen || !(host.clientWidth > 0)) {
    host.removeAttribute("data-kb-term-slack");
    return;
  }
  const box = screenBox(screen);
  host.setAttribute("data-kb-term-slack", `${Math.round(host.clientWidth - box.w)}x${Math.round(host.clientHeight - box.h)}`);
}

/**
 * Everything one `fitHostNow` pass reads, as one string: the host box, the
 * grid, the bounds, the device pixel ratio, the font family and its measured
 * cell, the font size now set and the screen's box. Two calls that answer the
 * same describe states from which a pass (not `fresh`) decides the same font
 * and the same Cropped. Null while layout has not caught up with the screen
 * xterm asked for: nothing read now may be remembered. For `FitterDeps.inputs`.
 */
export function fitInputs(
  term: FitTerm,
  host: HTMLElement,
  grid: { cols: number; rows: number },
  opts: Pick<HostFitOptions, "min" | "max" | "doc">,
): string | null {
  // A host that cannot be fitted reads nothing else.
  if (!(host.clientWidth > 0)) return "closed";
  const doc = opts.doc ?? document;
  const family = term.options.fontFamily || "monospace";
  const screen = host.querySelector<HTMLElement>(".xterm-screen");
  const box = screen ? screenBox(screen) : null;
  if (box && !box.laidOut) return null;
  // The cell is named by its measured value, not by the family alone: the same
  // family measures differently once its webfont has arrived.
  const ratio = measureCellRatio(doc, family);
  return [
    host.clientWidth,
    scrollbarGutter(term, host),
    host.clientHeight,
    grid.cols,
    grid.rows,
    opts.min,
    opts.max,
    doc.defaultView?.devicePixelRatio ?? 1,
    ratio.cellW,
    ratio.cellH,
    term.options.fontSize,
    box ? `${box.w}x${box.h}` : "none",
    family,
  ].join("|");
}

/**
 * Fit `term` into `host`. Returns null (and touches nothing) while the host
 * has no width: a closed `<details>` or an unmounted subtree must never fit
 * at zero and leave a minimum-size terminal behind.
 */
export function fitHostNow(
  term: FitTerm,
  host: HTMLElement,
  grid: { cols: number; rows: number },
  opts: HostFitOptions,
): HostFit | null {
  if (!(host.clientWidth > 0)) return null;
  const screen = host.querySelector<HTMLElement>(".xterm-screen");
  const ratio = measureCellRatio(opts.doc ?? document, term.options.fontFamily || "monospace");
  host.style.overflow = "";
  // The width the grid may take; the host's own width only decides Cropped.
  const gutter = scrollbarGutter(term, host);
  const width = Math.max(1, host.clientWidth - gutter);
  const planned = computeFit({
    width,
    height: host.clientHeight,
    cols: grid.cols,
    rows: grid.rows,
    cellW: ratio.cellW,
    cellH: ratio.cellH,
    min: opts.min,
    max: opts.max,
  });
  let fontSize = planned.fontSize;
  // The plan is the estimate; where the rendered cell can be predicted, take the
  // largest font whose predicted screen still fits (see the header).
  while (fontSize < opts.max) {
    const cell = predictCell(term, host, fontSize + 1, opts);
    if (!cell) break;
    const dpr = dprOf(opts.doc ?? document);
    if (cellSpan(grid.cols, cell.w, dpr) > width) break;
    if (host.clientHeight > 0 && cellSpan(grid.rows, cell.h, dpr) > host.clientHeight) break;
    fontSize += 1;
  }
  const plannedFont = fontSize;
  // A font at which the rendered screen already fits is never shrunk to a plan
  // that is only an estimate: the cell height the browser paints is rounded down
  // to whole device pixels, so in a host that is as tall as its content (no
  // bounded height) every refit would plan one step smaller than the font that
  // just fitted, and the font would ratchet to the floor, moving every picture
  // and cell under the reader. Growing to a larger plan still happens.
  const current = term.options.fontSize;
  // The box last read, and the font it was read at.
  let box = screen ? screenBox(screen) : null;
  let boxFont = current;
  if (
    !opts.fresh &&
    box &&
    typeof current === "number" &&
    current > plannedFont &&
    current >= opts.min &&
    current <= opts.max &&
    box.w <= width &&
    box.h <= host.clientHeight + 1
  ) {
    fontSize = current;
  }
  // Every font size gives another cell height, so a box that stays the same
  // across a font change is a screen that has not answered: nothing measured
  // against it says anything about that font.
  let answered = true;
  let measured = false;
  for (let i = 0; i < 4; i += 1) {
    term.options.fontSize = fontSize;
    if (!screen || !box) break;
    const now = screenBox(screen);
    if (typeof boxFont === "number" && boxFont !== fontSize && now.w === box.w && now.h === box.h) answered = false;
    box = now;
    boxFont = fontSize;
    const fits = box.w <= width && box.h <= host.clientHeight;
    if (fits || fontSize <= opts.min) {
      measured = true;
      break;
    }
    fontSize = Math.max(opts.min, fontSize - 1);
  }
  // The loop ends after a decrement it never applied: what is returned is what is set.
  term.options.fontSize = fontSize;
  if (screen) box = screenBox(screen);
  const cropped = box ? { x: box.w > host.clientWidth, y: box.h > host.clientHeight } : planned.cropped;
  if (cropped.x || cropped.y) host.style.overflow = "auto";
  // The gutter CSS gives the scrollbar: all of it wherever the grid leaves it (always, above the
  // font floor), never more than what is left beside the screen (it would add to the host's scroll extent).
  const room = `${box ? Math.min(gutter, Math.max(0, host.clientWidth - box.w)) : gutter}px`;
  if (host.style.getPropertyValue("--kb-term-gutter") !== room) host.style.setProperty("--kb-term-gutter", room);
  return { fontSize, cropped, verified: measured && answered };
}
