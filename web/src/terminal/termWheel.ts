// SCROLLPIN - wheel / drag routing for the terminal column.
//
// xterm scrolls its own buffer only while the pointer is over its element, and
// the page behind a terminal is pinned (terminalScrollLock). So a wheel over the
// column's chrome (bars, status line, gaps) would do nothing: this module routes
// it to the active terminal's `scrollLines`, with the same carried-remainder
// idea as the phone scroller. The same wheel travels the same distance over the
// chrome as over the grid: the distance is xterm's own (`xtermWheelPx`), never
// a second scale. Everything decidable without a real terminal is pure here;
// `registerWheelPanel` is the one DOM seam.

import { accumulateLines } from "./phone/scrollerCore";
import { sgrWheel, wantsWheelReports, type AltState } from "./altState";

export interface WheelTerm {
  readonly rows: number;
  readonly cols?: number | undefined;
  readonly element?: HTMLElement | undefined;
  scrollLines(n: number): void;
  /**
   * ALTSCREEN1: what the program in the pane asked for. Absent = the terminal is
   * always treated as being on its normal screen (today's behaviour, byte for byte).
   */
  altState?: () => AltState;
  /** ALTSCREEN1: one input frame to the program (false when it was not sent). */
  sendInput?: (data: string) => boolean;
}

/** Most wheel reports one wheel event may send (an inertial burst must not flood the program). */
export const MAX_ALT_WHEEL_REPORTS = 8;

const DOM_DELTA_LINE = 1;
const DOM_DELTA_PAGE = 2;
/** Used until the first measured cell height (a glyph row at the default font). */
export const FALLBACK_CELL_PX = 16;
/** CSS px xterm 6 scrolls per wheel tick (120 `wheelDelta` units) at `scrollSensitivity` 1. */
export const XTERM_PX_PER_TICK = 50;

/**
 * The distance xterm's own wheel handler scrolls for this event, in CSS px
 * (positive = towards the latest line): ticks from the browser's `wheelDeltaY`,
 * 50 px a tick, each event rounded away from zero. Null when the event carries
 * no `wheelDeltaY` (the caller then goes by `deltaY`).
 */
export function xtermWheelPx(e: { readonly deltaY: number; readonly wheelDeltaY?: number }): number | null {
  const w = e.wheelDeltaY;
  if (typeof w !== "number" || !Number.isFinite(w) || w === 0) return null;
  const px = (-w / 120) * XTERM_PX_PER_TICK;
  return px < 0 ? Math.floor(px) : Math.ceil(px);
}

/**
 * SCROLLKEYS - Shift+Home / Shift+End name the two ends of the scroll-back
 * (xterm binds Shift+PageUp / Shift+PageDown itself, and nothing for the
 * ends). Only the chord is decided here: the caller leaves the key to the
 * program when there is nothing to scroll (the alternate screen, no
 * scroll-back).
 */
export function scrollKey(ev: {
  readonly key: string;
  readonly shiftKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly metaKey: boolean;
}): "top" | "bottom" | null {
  if (!ev.shiftKey || ev.ctrlKey || ev.altKey || ev.metaKey) return null;
  if (ev.key === "Home") return "top";
  return ev.key === "End" ? "bottom" : null;
}

/**
 * Whole lines for one wheel event; the fractional remainder is carried. Pixel
 * (0), line (1) and page (2) delta modes are handled; one event never moves
 * more than a screenful, so an inertial burst cannot fling past the buffer.
 */
export function routeWheel(
  deltaY: number,
  deltaMode: number,
  rows: number,
  cellPx: number,
  remainder: number,
): { lines: number; remainder: number } {
  if (!Number.isFinite(deltaY) || deltaY === 0) return { lines: 0, remainder };
  // A direction flip drops the old remainder (it would eat the first line back).
  const carry = remainder !== 0 && Math.sign(remainder) !== Math.sign(deltaY) ? 0 : remainder;
  const cap = Math.max(1, Math.trunc(rows) || 1);
  let lines: number;
  let next: number;
  if (deltaMode === DOM_DELTA_PAGE) {
    lines = Math.trunc(deltaY * cap);
    next = 0;
  } else if (deltaMode === DOM_DELTA_LINE) {
    const total = carry + deltaY;
    lines = Math.trunc(total);
    next = total - lines;
  } else {
    const px = cellPx > 0 ? cellPx : FALLBACK_CELL_PX;
    const r = accumulateLines(carry, deltaY, px);
    lines = r.lines;
    next = r.acc;
  }
  if (lines > cap) lines = cap;
  if (lines < -cap) lines = -cap;
  return { lines, remainder: next };
}

/** Regions that own their own scrolling or typing: never hijacked. */
const OWN_SELECTOR = [
  "[role=dialog]",
  "[role=menu]",
  "[role=listbox]",
  "[data-kb-wheel-own]",
  ".kb-termshell__rail",
  ".kb-termshell__panel",
  ".kb-termshell__sheet",
  ".kb-term__findbar",
  ".kb-term-read__scroll",
  "input",
  "textarea",
  "select",
].join(",");

/**
 * True when `target` (or an ancestor below `boundary`) keeps its own scroll:
 * a named own-region, or computed overflow that actually has overflowing
 * content. `axis` "y" is for wheels; touch also honours sideways scrollers.
 */
export function isOptOut(target: Element | null, boundary: Element, axis: "y" | "both" = "y"): boolean {
  for (let el: Element | null = target; el && el !== boundary; el = el.parentElement) {
    if (el.matches(OWN_SELECTOR)) return true;
    const cs = getComputedStyle(el);
    if (/(auto|scroll)/.test(cs.overflowY) && el.scrollHeight > el.clientHeight) return true;
    if (axis === "both" && /(auto|scroll)/.test(cs.overflowX) && el.scrollWidth > el.clientWidth) return true;
  }
  return false;
}

/** Row height in CSS px from the rendered screen, else the fallback. */
export function cellPxOf(term: WheelTerm): number {
  const screen = term.element?.querySelector(".xterm-screen");
  const h = screen ? screen.getBoundingClientRect().height : 0;
  return term.rows > 0 && h > 0 ? h / term.rows : FALLBACK_CELL_PX;
}

export interface WheelPanel {
  /** The panel element (`.kb-term`). */
  el: HTMLElement;
  /** The wider scope whose wheel events this panel may take (the shell). */
  scope: HTMLElement;
  term(): WheelTerm | null;
  /** Carried fractional line. */
  remainder: number;
}

/** The panel under the pointer, else the focused one, else the only one. */
export function pickPanel(
  panels: readonly WheelPanel[],
  target: Element,
  x: number,
  y: number,
  active: Element | null,
): WheelPanel | null {
  const inScope = panels.filter((p) => p.scope.contains(target));
  if (inScope.length === 0) return null;
  const under = inScope.find((p) => p.el.contains(target));
  if (under) return under;
  const at = inScope.find((p) => {
    const r = p.el.getBoundingClientRect();
    return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
  });
  if (at) return at;
  const focused = active ? inScope.find((p) => p.el.contains(active)) : undefined;
  return focused ?? inScope[0] ?? null;
}

const registry: WheelPanel[] = [];

/** Document-level, capture phase, non-passive (it must be able to preventDefault). */
export function onDocumentWheel(e: WheelEvent): void {
  if (e.defaultPrevented || e.ctrlKey || e.deltaY === 0) return;
  const target = e.target instanceof Element ? e.target : null;
  if (!target) return;
  const panel = pickPanel(registry, target, e.clientX, e.clientY, document.activeElement);
  if (!panel) return;
  const term = panel.term();
  if (!term) return;
  // xterm's own handler owns events over its element.
  if (term.element?.contains(target)) return;
  if (isOptOut(target, panel.scope)) return;
  const alt = term.altState?.();
  if (alt?.alt) {
    // A full-screen program owns its own scrolling: the normal-screen buffer
    // behind it is not what the operator is looking at, so a `scrollLines` would
    // be dead. With mouse tracking on the wheel goes to the program (as xterm
    // does over the grid); without it this is a no-op that does NOT trap the
    // event (the page is pinned anyway).
    if (!(wantsWheelReports(alt) && alt.sgr && term.sendInput)) return;
    const ra = routeWheel(e.deltaY, e.deltaMode, term.rows, cellPxOf(term), panel.remainder);
    panel.remainder = ra.remainder;
    const n = Math.min(Math.abs(ra.lines), MAX_ALT_WHEEL_REPORTS);
    const cols = term.cols ?? 80;
    // The chrome has no cell: report the middle of the grid.
    const col = Math.ceil(cols / 2);
    const row = Math.ceil(term.rows / 2);
    for (let i = 0; i < n; i += 1) term.sendInput(sgrWheel(ra.lines < 0, col, row, cols, term.rows));
    e.preventDefault();
    return;
  }
  // xterm's distance for this event, as pixels; an event without `wheelDeltaY` goes by its own delta.
  const px = xtermWheelPx(e);
  const r = routeWheel(px ?? e.deltaY, px === null ? e.deltaMode : 0, term.rows, cellPxOf(term), panel.remainder);
  panel.remainder = r.remainder;
  if (r.lines !== 0) term.scrollLines(r.lines);
  e.preventDefault();
}

/** Register a panel; the document listener lives while any panel does. */
export function registerWheelPanel(p: Omit<WheelPanel, "remainder">): () => void {
  const panel: WheelPanel = { ...p, remainder: 0 };
  if (registry.length === 0) document.addEventListener("wheel", onDocumentWheel, { capture: true, passive: false });
  registry.push(panel);
  return () => {
    const i = registry.indexOf(panel);
    if (i >= 0) registry.splice(i, 1);
    if (registry.length === 0) document.removeEventListener("wheel", onDocumentWheel, { capture: true });
  };
}

/**
 * Phone: should a `touchmove` that began at `start` be cancelled? Yes when it
 * began outside the terminal viewport (which has its own scroller) and outside
 * every own-scroll region, so chrome drags never rubber-band the page.
 */
export function shouldBlockTouch(start: Element | null, root: Element): boolean {
  if (!start) return false;
  if (start.closest("[data-kb-term-viewport]")) return false;
  return !isOptOut(start, root, "both");
}
