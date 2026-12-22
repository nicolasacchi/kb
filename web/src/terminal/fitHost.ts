// FUTERMFIT — fit the live xterm into its host by fontSize only (never CSS
// `transform`/`zoom`, xterm issue 6023). The pure choice is `computeFit`; this
// module is the DOM half: measure the host, apply, then VERIFY against the
// rendered `.xterm-screen` (cell sizes are not linear in the font size) and
// step down at most 4 times.
//
// FUTERMFONT: the grid is measured by the screen's own BOX (`offsetWidth` /
// `offsetHeight`), never by its scroll extent. xterm nests its helper textarea
// (and the composition view) INSIDE `.xterm-screen` and parks the textarea at
// the cursor row of the last grid it synced; after a grid shrink from another
// client that row lies below the new, smaller screen, `scrollHeight` reports
// it, and the fit read "does not fit": a too-small font and a false Cropped
// that only a reload repaired.
//
// A pass forces layout several times (the cell probe, then every font it
// tries), so the fitter skips one that could not decide anything new:
// `fitInputs` names everything `fitHostNow` reads, and a pass run from the
// state another pass just left decides the same again.

import { computeFit, type FitResult } from "./fit";
import { measureCellRatio } from "./cellProbe";

export interface FitTerm {
  options: { fontSize?: number; fontFamily?: string };
}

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
}

/**
 * Everything one `fitHostNow` pass reads, as one string: the host box, the
 * grid, the bounds, the device pixel ratio, the font family and its measured
 * cell, the font size now set and the rendered screen's box. Two calls that
 * answer the same describe states from which a pass (not `fresh`) decides the
 * same font and the same Cropped. For `FitterDeps.inputs`.
 */
export function fitInputs(
  term: FitTerm,
  host: HTMLElement,
  grid: { cols: number; rows: number },
  opts: Pick<HostFitOptions, "min" | "max" | "doc">,
): string {
  // A host that cannot be fitted reads nothing else.
  if (!(host.clientWidth > 0)) return "closed";
  const doc = opts.doc ?? document;
  const family = term.options.fontFamily || "monospace";
  const screen = host.querySelector<HTMLElement>(".xterm-screen");
  // The cell is named by its measured value, not by the family alone: the same
  // family measures differently once its webfont has arrived.
  const ratio = measureCellRatio(doc, family);
  return [
    host.clientWidth,
    host.clientHeight,
    grid.cols,
    grid.rows,
    opts.min,
    opts.max,
    doc.defaultView?.devicePixelRatio ?? 1,
    ratio.cellW,
    ratio.cellH,
    term.options.fontSize,
    screen ? `${screen.offsetWidth}x${screen.offsetHeight}` : "none",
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
): FitResult | null {
  if (!(host.clientWidth > 0)) return null;
  const screen = host.querySelector<HTMLElement>(".xterm-screen");
  const ratio = measureCellRatio(opts.doc ?? document, term.options.fontFamily || "monospace");
  host.style.overflow = "";
  const planned = computeFit({
    width: host.clientWidth,
    height: host.clientHeight,
    cols: grid.cols,
    rows: grid.rows,
    cellW: ratio.cellW,
    cellH: ratio.cellH,
    min: opts.min,
    max: opts.max,
  });
  let fontSize = planned.fontSize;
  // A font at which the rendered screen already fits is never shrunk to a plan
  // that is only an estimate: the cell height the browser paints is rounded down
  // to whole device pixels, so in a host that is as tall as its content (no
  // bounded height) every refit would plan one step smaller than the font that
  // just fitted, and the font would ratchet to the floor, moving every picture
  // and cell under the reader. Growing to a larger plan still happens.
  const current = term.options.fontSize;
  if (
    !opts.fresh &&
    screen &&
    typeof current === "number" &&
    current > planned.fontSize &&
    current >= opts.min &&
    current <= opts.max &&
    screen.offsetWidth <= host.clientWidth &&
    screen.offsetHeight <= host.clientHeight + 1
  ) {
    fontSize = current;
  }
  for (let i = 0; i < 4; i += 1) {
    term.options.fontSize = fontSize;
    if (!screen) break;
    const fits = screen.offsetWidth <= host.clientWidth && screen.offsetHeight <= host.clientHeight;
    if (fits || fontSize <= opts.min) break;
    fontSize = Math.max(opts.min, fontSize - 1);
  }
  // The loop ends after a decrement it never applied: what is returned is what is set.
  term.options.fontSize = fontSize;
  const cropped = screen
    ? { x: screen.offsetWidth > host.clientWidth, y: screen.offsetHeight > host.clientHeight }
    : planned.cropped;
  if (cropped.x || cropped.y) host.style.overflow = "auto";
  return { fontSize, cropped };
}
