// T15 - the kitty placeholder renderer: draw each picture over its cells.
//
// omp draws tool-result pictures as rows of U+10EEEE placeholder cells whose
// foreground colour carries the image id. Plain xterm shows them as tofu.
// This renderer scans the rows around the viewport for those cells, groups
// the visible ones per picture, and lays one cropped `<img>` per group in an
// overlay inside `.xterm-screen`, so the picture appears exactly where the
// cells are and scrolls with them. It also recolours the placeholder glyphs
// to the background (a decoration per run) so no tofu or diacritic spills
// past the picture edge.
//
// The rules scrolling depends on:
//   - ONE pass per animation frame. A pass runs in xterm's render event (so
//     text and pictures are painted in the same frame, from the same
//     `viewportY`); every other trigger only marks the layer dirty for the
//     next frame, and a frame that already had its pass defers to the next.
//   - A pass forces no layout: the cell metrics are measured only after
//     something that can move a cell (a resize, a font change, a new device
//     pixel ratio), then verified once on the following frame.
//   - A cell's string is read only when its code point can belong to a
//     placeholder, so rows of ordinary text cost no string per cell; and
//     while no picture is near and the view has not moved, only the viewport
//     is scanned, so plain output costs one screen of cells a frame.
//   - Decorations live only for runs inside the scan window (a screen above
//     the viewport through a screen below): their number is bounded by the
//     window, never by the distance scrolled.
//   - `minimumContrastRatio` is a terminal-wide option whose every change
//     makes xterm drop its glyph atlas and repaint the whole screen. It is
//     taken (set to 1) once, when the first placeholder run is decorated, and
//     given back only by `dispose()` or `restoreContrastIfNoPictures()`;
//     never because a picture scrolled in or out.
//
// It never reads an xterm private field. Cell metrics come from an
// injectable `measure()`.
//
// not handled: the kitty placement id carried in SGR 58 (the tap already
// resolved placements into the ImageDef box), per-row-run groups for
// sparse or overwritten rows (a group is one rectangle of its visible
// cells), and z-order against text written over a picture.

import { decodePlaceholder, type Cell } from "./decode";
import { DIAC, DIAC_INDEX, PH } from "./diacritics";
import type { ImageDefStore } from "./imageDefs";
import { prefetchWindow, type MediaCache } from "./media";

// ---- the slice of xterm this module touches (structural; `attach.ts`
// casts the real Terminal to it, tests pass a scripted fake) --------------

export interface GfxDisposable {
  dispose(): void;
}
export interface GfxMarker extends GfxDisposable {
  readonly line: number;
  readonly isDisposed: boolean;
}
export interface GfxCell {
  /**
   * xterm's `getCode`: the cell's code point, or for a cell holding several
   * (a base with combining marks) the last UTF-16 unit of its string. No
   * string is built to answer it.
   */
  getCode(): number;
  getChars(): string;
  isFgRGB(): boolean;
  isFgPalette(): boolean;
  getFgColor(): number;
}
export interface GfxLine {
  getCell(x: number, reuse?: GfxCell): GfxCell | undefined;
}
export interface GfxBuffer {
  readonly viewportY: number;
  readonly baseY: number;
  readonly cursorY: number;
  readonly length: number;
  getLine(y: number): GfxLine | undefined;
  getNullCell(): GfxCell;
}
export interface GfxDecorationOptions {
  marker: GfxMarker;
  x: number;
  width: number;
  height: number;
  foregroundColor: string;
  backgroundColor: string;
  layer: "top";
}
export interface GfxTerm {
  readonly element: HTMLElement | undefined;
  readonly rows: number;
  readonly cols: number;
  readonly buffer: { readonly active: GfxBuffer };
  /** The live option bag (xterm's `options`); only the contrast ratio is touched. */
  readonly options?: { minimumContrastRatio?: number };
  /** Fires after xterm painted rows; a scroll always ends in one. */
  onRender(cb: () => void): GfxDisposable;
  onResize(cb: () => void): GfxDisposable;
  registerMarker(cursorYOffset?: number): GfxMarker | undefined;
  registerDecoration(opts: GfxDecorationOptions): GfxDisposable | undefined;
}

/** What `measure()` reports: the css cell size and the device pixel ratio. */
export interface Metrics {
  cw: number;
  ch: number;
  dpr: number;
}

export interface ScannedCell extends Cell {
  /** Column of the cell and its absolute buffer line. */
  x: number;
  abs: number;
}

export interface RendererStats {
  imgCreated: number;
  decosCreated: number;
  decosDisposed: number;
  /** Passes that found something to lay out or to clean up. */
  frames: number;
}

export interface RendererOptions {
  /** Terminal background as `#rrggbb` (see `normalizeBg`). */
  bg: string;
  measure?: () => Metrics;
  /** rAF seam for tests. */
  requestFrame?: (cb: () => void) => number;
  cancelFrame?: (handle: number) => void;
  /**
   * The placeholder cells of the scan window, once per pass that found any
   * (the media prefetch reads the ids from it instead of scanning again).
   */
  onWindow?: (cells: readonly ScannedCell[]) => void;
}

type GroupKind = "img" | "missing" | "pending";

interface GroupEl {
  kind: GroupKind;
  clip: HTMLDivElement;
  inner: HTMLElement;
  /** Def version / object URL the `<img>` currently shows. */
  ver: number;
  src: string;
  seen: number;
  /** What the clip and the inner box were last written as (an unchanged box is not written again). */
  clipBox: string;
  innerBox: string;
  verAttr: number;
}

interface Group {
  key: string;
  id: number;
  originAbs: number;
  originCol: number;
  minX: number;
  maxX: number;
  minY: number;
  maxY: number;
  maxRow: number;
  maxCol: number;
}

/** Black as `#rrggbb`. */
export const FALLBACK_BG = "#000000"; // kb-literal: xterm decoration colours accept only #rrggbb, so no var() token can stand here

/**
 * Normalise a CSS colour to the `#rrggbb` form xterm's decoration options
 * accept. Handles hex, `rgb()`/`rgba()`, and (in a browser) any other
 * syntax through a canvas round trip. Falls back to black.
 */
export function normalizeBg(css: string): string {
  const s = css.trim();
  const hex6 = /^#([0-9a-f]{6})(?:[0-9a-f]{2})?$/i.exec(s);
  if (hex6) return `#${hex6[1].toLowerCase()}`;
  const hex3 = /^#([0-9a-f])([0-9a-f])([0-9a-f])$/i.exec(s);
  if (hex3) return `#${hex3[1]}${hex3[1]}${hex3[2]}${hex3[2]}${hex3[3]}${hex3[3]}`.toLowerCase();
  const rgb = /^rgba?\(\s*(\d{1,3})[\s,]+(\d{1,3})[\s,]+(\d{1,3})/i.exec(s);
  if (rgb) {
    const to = (n: string): string => Math.min(255, Number(n)).toString(16).padStart(2, "0");
    return `#${to(rgb[1])}${to(rgb[2])}${to(rgb[3])}`;
  }
  if (s !== "" && typeof document !== "undefined") {
    try {
      const ctx = document.createElement("canvas").getContext("2d");
      if (ctx) {
        ctx.fillStyle = FALLBACK_BG;
        ctx.fillStyle = s;
        const out = ctx.fillStyle;
        const m = /^#([0-9a-f]{6})$/i.exec(out);
        if (m) return `#${m[1].toLowerCase()}`;
      }
    } catch {
      // no canvas: fall through
    }
  }
  return FALLBACK_BG;
}

/** The lowest combining mark of the table: every code below it is ordinary text. */
const MIN_MARK = Math.min(...DIAC);

/**
 * Can a cell whose `getCode()` is `code` be a placeholder? A bare placeholder
 * reports U+10EEEE; one with marks reports its last mark (a table entry, or
 * the low surrogate of an astral one). Everything else is skipped without
 * building the cell's string.
 */
function maybePlaceholder(code: number): boolean {
  if (code < MIN_MARK) return false;
  return code === PH || (code >= 0xdc00 && code <= 0xdfff) || DIAC_INDEX.has(code);
}

export class PlaceholderRenderer {
  readonly stats: RendererStats = { imgCreated: 0, decosCreated: 0, decosDisposed: 0, frames: 0 };

  private readonly term: GfxTerm;
  private readonly defs: ImageDefStore;
  private readonly media: MediaCache;
  private readonly screen: HTMLElement;
  private readonly overlay: HTMLDivElement;
  private readonly measureFn: () => Metrics;
  private readonly reqFrame: (cb: () => void) => number;
  private readonly cancelFrame: (h: number) => void;
  private readonly onWindow: ((cells: readonly ScannedCell[]) => void) | undefined;
  private readonly subs: GfxDisposable[] = [];
  private readonly groups = new Map<string, GroupEl>();
  /** marker -> (run key -> decoration) */
  private readonly decos = new Map<GfxMarker, Map<string, GfxDisposable>>();
  /** The terminal's own `minimumContrastRatio` while this renderer holds it at 1. */
  private contrastBase: number | undefined;
  private bg: string;
  private tickHandle = 0;
  private tickQueued = false;
  /** Something changed since the last pass. */
  private dirty = false;
  /** This animation frame already had its pass. */
  private inFrame = false;
  /** A pass is on the stack (a decoration registered from it may fire a render). */
  private passing = false;
  /** The metrics the pictures are laid out with; null until the first measurement. */
  private metrics: Metrics | null = null;
  private metricsStale = true;
  /** The metrics were just measured: look once more on the next frame. */
  private verify = false;
  /** What told the last measurement apart: xterm's inline screen size and the device pixel ratio. */
  private screenSig = "";
  /** The next pass scans the whole window even with no picture near (see `pass`). */
  private wide = true;
  /** Rows between the viewport and the live bottom at the last whole-window scan. */
  private behind = -1;
  private published = "";
  private resizeObs: { disconnect(): void } | null = null;
  private disposed = false;

  constructor(term: GfxTerm, defs: ImageDefStore, media: MediaCache, opts: RendererOptions) {
    this.term = term;
    this.defs = defs;
    this.media = media;
    this.bg = opts.bg;
    this.onWindow = opts.onWindow;
    const screen = term.element?.querySelector<HTMLElement>(".xterm-screen") ?? null;
    if (screen === null) throw new Error("PlaceholderRenderer: terminal is not open");
    this.screen = screen;
    this.measureFn = opts.measure ?? ((): Metrics => this.defaultMeasure());
    this.reqFrame = opts.requestFrame ?? ((cb: () => void) => requestAnimationFrame(cb));
    this.cancelFrame = opts.cancelFrame ?? ((h: number) => cancelAnimationFrame(h));
    const overlay = document.createElement("div");
    overlay.className = "kbgfx-overlay";
    screen.appendChild(overlay);
    this.overlay = overlay;
    // xterm's render event is the frame the text is painted in, and a scroll
    // always ends in one: the pass runs there, so a picture never trails its
    // rows. A second render in a frame that had its pass waits for the next.
    this.subs.push(
      term.onRender(() => {
        this.dirty = true;
        if (this.inFrame || this.passing) this.queueTick();
        else this.pass();
      }),
    );
    this.subs.push(term.onResize(() => this.notifyMetricsChanged()));
    // A font change (the fitter's delayed passes) moves every cell, and xterm
    // does not always announce it through the events above: the screen
    // element's own size is the signal that always follows.
    if (typeof ResizeObserver !== "undefined") {
      const obs = new ResizeObserver(() => this.notifyMetricsChanged());
      obs.observe(screen);
      this.resizeObs = obs;
    }
  }

  /** The cell size or the font changed: measure and lay the pictures out again on the next frame. */
  notifyMetricsChanged(): void {
    this.metricsStale = true;
    this.schedule();
  }

  /** The overlay element (hit-testing and tests). */
  get overlayEl(): HTMLElement {
    return this.overlay;
  }

  /** Live decoration count (`created - disposed` must equal this). */
  get liveDecorations(): number {
    let n = 0;
    for (const m of this.decos.values()) n += m.size;
    return n;
  }

  /** The visible picture groups as screen-space css rects (lightbox hit-test). */
  hitTest(clientX: number, clientY: number): number | null {
    for (const el of this.groups.values()) {
      if (el.kind !== "img") continue;
      const r = el.clip.getBoundingClientRect();
      if (clientX >= r.left && clientX < r.right && clientY >= r.top && clientY < r.bottom) {
        return Number(el.clip.dataset.kbgfxId);
      }
    }
    return null;
  }

  /** Something the pictures depend on changed: one pass on the next frame. */
  schedule(): void {
    if (this.disposed) return;
    this.dirty = true;
    this.wide = true;
    this.queueTick();
  }

  /** Lay out now (a caller that changed the buffer or the stores itself and cannot wait a frame). */
  render(): void {
    this.wide = true;
    this.pass();
  }

  /** Recolour for a new terminal background: decorations are rebuilt, clips repainted. */
  setTheme(bg: string): void {
    this.bg = bg;
    this.disposeAllDecorations();
    for (const el of this.groups.values()) el.clip.style.background = bg;
    // The whole window: the rows a screen away lost their decorations too.
    this.render();
  }

  /**
   * Give the terminal its own `minimumContrastRatio` back when the last pass
   * found no placeholder run in the window. For the one moment a terminal is
   * rebuilt from nothing (its buffer was just reset); scrolling never calls it.
   */
  restoreContrastIfNoPictures(): void {
    if (!this.disposed && this.decos.size === 0) this.releaseContrast();
  }

  /** Placeholder cells in rows `[start, start + count)` of the buffer (absolute lines). */
  private scan(start: number, count: number): ScannedCell[] {
    const buf = this.term.buffer.active;
    const cols = this.term.cols;
    const out: ScannedCell[] = [];
    const reuse = buf.getNullCell();
    for (let y = 0; y < count; y += 1) {
      const line = buf.getLine(start + y);
      if (line === undefined) continue;
      let prev: Cell | null = null;
      for (let x = 0; x < cols; x += 1) {
        const c = line.getCell(x, reuse);
        if (c === undefined) break;
        if (maybePlaceholder(c.getCode())) {
          const d = decodePlaceholder(c.getChars(), c.isFgRGB(), c.isFgPalette(), c.getFgColor(), prev);
          if (d !== null) {
            out.push({ id: d.id, row: d.row, col: d.col, x, abs: start + y });
            prev = d;
            continue;
          }
        }
        prev = null;
      }
    }
    return out;
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    if (this.tickQueued) this.cancelFrame(this.tickHandle);
    this.tickQueued = false;
    this.resizeObs?.disconnect();
    this.resizeObs = null;
    for (const s of this.subs) s.dispose();
    this.subs.length = 0;
    this.disposeAllDecorations();
    this.releaseContrast();
    this.groups.clear();
    this.overlay.remove();
  }

  private queueTick(): void {
    if (this.disposed || this.tickQueued) return;
    this.tickQueued = true;
    this.tickHandle = this.reqFrame(() => this.tick());
  }

  /**
   * The start of an animation frame, as far as this layer is concerned: the
   * frame's pass is free again, a fresh measurement is verified (one taken in
   * the frame the font changed can still describe the previous screen), and a
   * pass runs if anything is dirty. A stable measurement with nothing dirty
   * ends the chain, so an idle terminal schedules nothing.
   */
  private tick(): void {
    this.tickQueued = false;
    if (this.disposed) return;
    this.inFrame = false;
    if (this.verify) {
      this.verify = false;
      const m = this.measureFn();
      const was = this.metrics;
      this.metricsStale = false;
      if (was === null || m.cw !== was.cw || m.ch !== was.ch || m.dpr !== was.dpr) {
        this.metrics = m;
        this.verify = true;
        this.dirty = true;
      }
    }
    if (this.dirty) this.pass();
  }

  /** One pass: scan the window, lay the visible pictures out, sync the decorations. */
  private pass(): void {
    if (this.disposed) return;
    if (this.passing) {
      // Re-entered from inside a pass (a decoration made xterm render at once): next frame.
      this.schedule();
      return;
    }
    this.passing = true;
    try {
      this.dirty = false;
      const buf = this.term.buffer.active;
      const rows = this.term.rows;
      const viewportY = buf.viewportY;
      // The rows outside the viewport are scanned while a picture is near
      // (its decorations exist), after the view moved against the buffer (a
      // user scroll) and after a store or metric change. Output arriving at a
      // view that holds still is seen in the viewport, which is scanned
      // always; a picture that crossed the whole screen between two frames is
      // picked up by the next scroll, a screen before it shows.
      const behind = buf.baseY - viewportY;
      const whole = this.wide || this.decos.size > 0 || behind !== this.behind;
      const win = whole ? prefetchWindow(viewportY, rows, buf.length) : { start: viewportY, count: rows };
      if (whole) {
        this.wide = false;
        this.behind = behind;
      }
      const cells = this.scan(win.start, win.count);
      // Nothing to draw and nothing to take down: no measurement, no frame, no DOM write.
      if (cells.length === 0 && this.groups.size === 0 && this.decos.size === 0) return;
      this.stats.frames += 1;
      this.inFrame = true;
      this.queueTick();
      if (cells.length > 0) this.onWindow?.(cells);
      this.layout(cells, viewportY, rows);
      this.syncDecorations(cells, win.start, win.start + win.count);
      this.publishStats();
    } finally {
      this.passing = false;
    }
  }

  /**
   * The metrics for this pass. Measuring forces a layout, so it happens only
   * when a cell can have moved: a notified change, xterm resizing its screen
   * element (it writes the size inline, which reads back without a layout),
   * or a new device pixel ratio.
   */
  private currentMetrics(): Metrics {
    const s = this.screen.style;
    const sig = `${s.width}|${s.height}|${typeof window === "undefined" ? 1 : window.devicePixelRatio}`;
    if (sig !== this.screenSig) {
      this.screenSig = sig;
      this.metricsStale = true;
    }
    if (this.metrics === null || this.metricsStale) {
      this.metrics = this.measureFn();
      this.metricsStale = false;
      this.verify = true;
    }
    return this.metrics;
  }

  /** Lay one clip per picture over its visible cells; `viewportY` is the row the scan was taken at. */
  private layout(cells: readonly ScannedCell[], viewportY: number, rows: number): void {
    const groups = new Map<string, Group>();
    let cur: Group | undefined;
    for (const c of cells) {
      const y = c.abs - viewportY;
      if (y < 0 || y >= rows) continue;
      const originAbs = c.abs - c.row;
      const originCol = c.x - c.col;
      // The cells of a run share their picture: the key is built once per run, not per cell.
      if (cur === undefined || cur.id !== c.id || cur.originAbs !== originAbs || cur.originCol !== originCol) {
        const key = `${c.id}:${originAbs}:${originCol}`;
        cur = groups.get(key);
        if (cur === undefined) {
          cur = { key, id: c.id, originAbs, originCol, minX: Infinity, maxX: -1, minY: Infinity, maxY: -1, maxRow: 0, maxCol: 0 };
          groups.set(key, cur);
        }
      }
      cur.minX = Math.min(cur.minX, c.x);
      cur.maxX = Math.max(cur.maxX, c.x);
      cur.minY = Math.min(cur.minY, y);
      cur.maxY = Math.max(cur.maxY, y);
      cur.maxRow = Math.max(cur.maxRow, c.row);
      cur.maxCol = Math.max(cur.maxCol, c.col);
    }
    if (groups.size > 0) {
      const m = this.currentMetrics();
      const snap = (v: number): number => Math.round(v * m.dpr) / m.dpr;
      for (const [key, g] of groups) {
        const def = this.defs.get(g.id);
        const loaded = def === undefined ? undefined : this.media.peek(def.sha);
        // A load that gave up shows "image unavailable" and is asked again
        // once its cooldown has passed (no-op otherwise).
        if (def !== undefined && loaded === "missing") this.media.retryIfDue(def.sha);
        const kind: GroupKind =
          def === undefined || loaded === "missing"
            ? "missing"
            : loaded === undefined
              ? "pending"
              : "img";
        let el = this.groups.get(key);
        if (el !== undefined && el.kind !== kind) {
          el.clip.remove();
          this.groups.delete(key);
          el = undefined;
        }
        if (el === undefined) {
          el = this.createGroup(kind, g.id);
          this.groups.set(key, el);
        }
        el.seen = this.stats.frames;
        if (def !== undefined && el.verAttr !== def.version) {
          el.verAttr = def.version;
          el.clip.dataset.kbgfxVer = String(def.version);
        }

        const left = snap(g.minX * m.cw);
        const top = snap(g.minY * m.ch);
        const width = snap((g.maxX + 1) * m.cw) - left;
        const height = snap((g.maxY + 1) * m.ch) - top;
        const clipBox = `${left},${top},${width},${height}`;
        if (el.clipBox !== clipBox) {
          el.clipBox = clipBox;
          const s = el.clip.style;
          s.left = `${left}px`;
          s.top = `${top}px`;
          s.width = `${width}px`;
          s.height = `${height}px`;
        }

        let il = 0;
        let it = 0;
        let iw = width;
        let ih = height;
        if (kind === "img" && def !== undefined && loaded !== undefined && loaded !== "missing") {
          // The FULL virtual picture box, which may extend past the clip
          // (cropped, never squashed). The inner box stays where it is while
          // only the crop moves, so a scroll rewrites the clip alone.
          const C = def.cols > 0 ? def.cols : g.maxCol + 1;
          const R = def.rows > 0 ? def.rows : g.maxRow + 1;
          const boxL = snap(g.originCol * m.cw);
          const boxT = snap((g.originAbs - viewportY) * m.ch);
          il = boxL - left;
          it = boxT - top;
          iw = snap((g.originCol + C) * m.cw) - boxL;
          ih = snap((g.originAbs + R - viewportY) * m.ch) - boxT;
          const img = el.inner as HTMLImageElement;
          if (el.ver !== def.version || el.src !== loaded.url) {
            const first = el.ver === -1;
            img.src = loaded.url;
            el.ver = def.version;
            el.src = loaded.url;
            if (first) this.stats.imgCreated += 1;
          }
        }
        // Otherwise: a neutral box over the visible rectangle, not the whole virtual box.
        const innerBox = `${il},${it},${iw},${ih}`;
        if (el.innerBox !== innerBox) {
          el.innerBox = innerBox;
          const s = el.inner.style;
          s.left = `${il}px`;
          s.top = `${it}px`;
          s.width = `${iw}px`;
          s.height = `${ih}px`;
        }
      }
    }
    for (const [key, el] of this.groups) {
      if (el.seen !== this.stats.frames) {
        el.clip.remove();
        this.groups.delete(key);
      }
    }
  }

  /** Mirror the decoration counters into the DOM (the e2e suite reads attributes, never a global). */
  private publishStats(): void {
    const live = this.liveDecorations;
    const now = `${this.stats.decosCreated},${this.stats.decosDisposed},${live}`;
    if (now === this.published) return;
    this.published = now;
    const d = this.overlay.dataset;
    d.kbgfxDecosCreated = String(this.stats.decosCreated);
    d.kbgfxDecosDisposed = String(this.stats.decosDisposed);
    d.kbgfxDecosLive = String(live);
  }

  private defaultMeasure(): Metrics {
    const r = this.screen.getBoundingClientRect();
    return {
      cw: r.width / this.term.cols,
      ch: r.height / this.term.rows,
      dpr: window.devicePixelRatio || 1,
    };
  }

  private createGroup(kind: GroupKind, id: number): GroupEl {
    const clip = document.createElement("div");
    clip.className = "kbgfx-clip";
    clip.style.background = this.bg;
    clip.dataset.kbgfxId = String(id);
    let inner: HTMLElement;
    if (kind === "img") {
      const img = document.createElement("img");
      img.className = "kbgfx-img";
      img.draggable = false;
      img.alt = "";
      inner = img;
    } else {
      inner = document.createElement("div");
      inner.className = kind === "missing" ? "kbgfx-missing" : "kbgfx-pending";
      if (kind === "missing") inner.textContent = "image unavailable";
    }
    clip.appendChild(inner);
    this.overlay.appendChild(clip);
    return { kind, clip, inner, ver: -1, src: "", seen: 0, clipBox: "", innerBox: "", verAttr: -1 };
  }

  private dropMarker(marker: GfxMarker, runs: Map<string, GfxDisposable>): void {
    for (const d of runs.values()) {
      d.dispose();
      this.stats.decosDisposed += 1;
    }
    if (!marker.isDisposed) marker.dispose();
    this.decos.delete(marker);
  }

  private disposeAllDecorations(): void {
    for (const [marker, runs] of this.decos) this.dropMarker(marker, runs);
  }

  /**
   * xterm's `minimumContrastRatio` also lifts a decoration's foreground
   * override, so a placeholder glyph painted in the background colour would
   * come back visible (and spill a pixel past the cell). The ratio is a
   * property of the whole glyph atlas (xterm rebuilds the atlas and repaints
   * every row when it changes), so it is taken once for a terminal that shows
   * pictures and never toggled with the viewport.
   */
  private holdContrast(): void {
    const o = this.term.options;
    if (o === undefined || this.contrastBase !== undefined) return;
    const own = o.minimumContrastRatio;
    if (own === undefined || own === 1) return;
    this.contrastBase = own;
    o.minimumContrastRatio = 1;
  }

  private releaseContrast(): void {
    const o = this.term.options;
    if (o === undefined || this.contrastBase === undefined) return;
    o.minimumContrastRatio = this.contrastBase;
    this.contrastBase = undefined;
  }

  /**
   * The U+10EEEE glyph (and its diacritics) is painted by xterm in the id
   * colour and can spill about a pixel past the cell. Recolour exactly the
   * placeholder runs to the background through the decoration API so nothing
   * is left to spill. One decoration per (line, contiguous run), for the lines
   * `[start, end)` of the scan window only: a row arrives in the viewport
   * already recoloured, and a row that left the window gives its marker back.
   */
  private syncDecorations(cells: readonly ScannedCell[], start: number, end: number): void {
    const runs: Array<{ abs: number; x0: number; n: number }> = [];
    for (const c of cells) {
      const last = runs[runs.length - 1];
      if (last !== undefined && last.abs === c.abs && last.x0 + last.n === c.x) last.n += 1;
      else runs.push({ abs: c.abs, x0: c.x, n: 1 });
    }
    if (runs.length > 0) this.holdContrast();
    const wanted = new Map<number, Set<string>>();
    for (const r of runs) {
      let s = wanted.get(r.abs);
      if (s === undefined) {
        s = new Set();
        wanted.set(r.abs, s);
      }
      s.add(`${r.x0}:${r.n}`);
    }
    // Drop decorations whose marker died (the line was cleared or trimmed),
    // whose line left the window, or whose run is gone from its line.
    const markerByLine = new Map<number, GfxMarker>();
    for (const [marker, m] of this.decos) {
      const abs = marker.line;
      const keep = marker.isDisposed || abs < start || abs >= end ? undefined : wanted.get(abs);
      if (keep === undefined) {
        this.dropMarker(marker, m);
        continue;
      }
      for (const [k, d] of m) {
        if (!keep.has(k)) {
          d.dispose();
          m.delete(k);
          this.stats.decosDisposed += 1;
        }
      }
      markerByLine.set(abs, marker);
    }
    const buf = this.term.buffer.active;
    const cursorAbs = buf.baseY + buf.cursorY;
    for (const r of runs) {
      const k = `${r.x0}:${r.n}`;
      let marker = markerByLine.get(r.abs);
      let m = marker === undefined ? undefined : this.decos.get(marker);
      if (m?.has(k) === true) continue;
      if (marker === undefined || m === undefined) {
        marker = this.term.registerMarker(r.abs - cursorAbs);
        if (marker === undefined) continue;
        m = new Map();
        this.decos.set(marker, m);
        markerByLine.set(r.abs, marker);
      }
      const d = this.term.registerDecoration({
        marker, x: r.x0, width: r.n, height: 1,
        foregroundColor: this.bg, backgroundColor: this.bg, layer: "top",
      });
      if (d !== undefined) {
        m.set(k, d);
        this.stats.decosCreated += 1;
      }
    }
    // A marker whose every registration was refused holds nothing: give it back.
    for (const [marker, m] of this.decos) if (m.size === 0) this.dropMarker(marker, m);
  }
}
