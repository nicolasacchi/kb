// Test support for the placeholder renderer / attach facade: a scripted
// xterm stand-in (buffer lines, markers, decorations, event listeners) that
// also counts what a scroll must not multiply: writes to the contrast option,
// cell strings built, and the full refreshes xterm would owe for a decoration.
// Not imported by production code (the `lazy.test.ts` walk skips *.test.*
// only, and this file is under terminal/gfx so it is inside the allowed tree).

import { DIAC, PH } from "./diacritics";
import type {
  GfxCell,
  GfxDecorationOptions,
  GfxDisposable,
  GfxMarker,
  GfxTerm,
} from "./renderer";

export interface FakeCell {
  ch: string;
  fg?: number;
}

export class FakeMarker implements GfxMarker {
  isDisposed = false;
  constructor(public line: number) {}
  dispose(): void {
    this.isDisposed = true;
  }
}

export interface FakeDecoration extends GfxDisposable {
  opts: GfxDecorationOptions;
  disposed: boolean;
}

export const ph = (row: number, col: number): string =>
  String.fromCodePoint(PH) + String.fromCodePoint(DIAC[row]) + String.fromCodePoint(DIAC[col]);

/**
 * An animation-frame queue driven by hand: `run()` is one frame (the
 * callbacks queued before it began, in order; one queued during it waits for
 * the next).
 */
export class FakeFrames {
  private queue: Array<{ id: number; cb: () => void }> = [];
  private next = 1;
  readonly request = (cb: () => void): number => {
    const id = this.next;
    this.next += 1;
    this.queue.push({ id, cb });
    return id;
  };
  readonly cancel = (id: number): void => {
    this.queue = this.queue.filter((f) => f.id !== id);
  };

  get pending(): number {
    return this.queue.length;
  }

  run(): void {
    const batch = this.queue;
    this.queue = [];
    for (const f of batch) f.cb();
  }

  /** Frames until nothing is queued (at most `max`); the number that ran. */
  settle(max = 10): number {
    let n = 0;
    while (this.queue.length > 0 && n < max) {
      this.run();
      n += 1;
    }
    return n;
  }
}

export class FakeTerm {
  readonly element: HTMLElement;
  readonly screen: HTMLElement;
  viewportY = 0;
  baseY = 0;
  cursorY = 0;
  lines: FakeCell[][] = [];
  markers: FakeMarker[] = [];
  decorations: FakeDecoration[] = [];
  selection = false;
  /** Assignments to `options.minimumContrastRatio` (each one costs xterm its glyph atlas). */
  optionWrites = 0;
  /** `getChars()` calls (a string per call in xterm). */
  charReads = 0;
  /** `getCell()` calls. */
  cellReads = 0;
  /** Decorations registered or disposed while live: xterm owes a full refresh for each. */
  refreshes = 0;
  /** xterm renders in the next frame; set this to fire the render from inside `registerDecoration`. */
  renderOnDecoration = false;
  readonly options: { minimumContrastRatio: number };
  private contrast = 1;
  private readonly listeners = { render: new Set<() => void>(), resize: new Set<() => void>() };

  constructor(public cols = 20, public rows = 10) {
    this.element = document.createElement("div");
    this.screen = document.createElement("div");
    this.screen.className = "xterm-screen";
    this.element.appendChild(this.screen);
    document.body.appendChild(this.element);
    const self = this;
    this.options = {
      get minimumContrastRatio(): number {
        return self.contrast;
      },
      set minimumContrastRatio(v: number) {
        self.optionWrites += 1;
        self.contrast = v;
      },
    };
  }

  get listenerCount(): number {
    return this.listeners.render.size + this.listeners.resize.size;
  }

  get liveDecorations(): number {
    return this.decorations.filter((d) => !d.disposed).length;
  }

  get liveMarkers(): number {
    return this.markers.filter((m) => !m.isDisposed).length;
  }

  asTerm(): GfxTerm & { hasSelection(): boolean } {
    const self = this;
    const sub = (set: Set<() => void>) => (cb: () => void): GfxDisposable => {
      set.add(cb);
      return { dispose: () => void set.delete(cb) };
    };
    const cellOf = (c: FakeCell): GfxCell => ({
      // xterm: the code point of a single character, the last UTF-16 unit of a combined string.
      getCode: () => {
        if (c.ch === "") return 0;
        const first = c.ch.codePointAt(0) ?? 0;
        return String.fromCodePoint(first).length === c.ch.length ? first : c.ch.charCodeAt(c.ch.length - 1);
      },
      getChars: () => {
        self.charReads += 1;
        return c.ch;
      },
      isFgRGB: () => c.fg !== undefined,
      isFgPalette: () => false,
      getFgColor: () => c.fg ?? 0,
    });
    const blank: FakeCell = { ch: "" };
    return {
      element: self.element,
      get rows() {
        return self.rows;
      },
      get cols() {
        return self.cols;
      },
      options: self.options,
      buffer: {
        active: {
          get viewportY() {
            return self.viewportY;
          },
          get baseY() {
            return self.baseY;
          },
          get cursorY() {
            return self.cursorY;
          },
          get length() {
            return Math.max(self.lines.length, self.baseY + self.rows);
          },
          getLine: (y: number) => {
            const line = self.lines[y];
            if (line === undefined) return undefined;
            return {
              getCell: (x: number) => {
                self.cellReads += 1;
                return cellOf(line[x] ?? blank);
              },
            };
          },
          getNullCell: () => cellOf(blank),
        },
      },
      onRender: sub(self.listeners.render),
      onResize: sub(self.listeners.resize),
      registerMarker: (offset?: number) => {
        const m = new FakeMarker(self.baseY + self.cursorY + (offset ?? 0));
        self.markers.push(m);
        return m;
      },
      registerDecoration: (opts: GfxDecorationOptions) => {
        const d: FakeDecoration = {
          opts,
          disposed: false,
          dispose() {
            if (!d.disposed) self.refreshes += 1;
            d.disposed = true;
          },
        };
        self.decorations.push(d);
        self.refreshes += 1;
        if (self.renderOnDecoration) self.fire("render");
        return d;
      },
      hasSelection: () => self.selection,
    };
  }

  fire(kind: "render" | "resize"): void {
    for (const cb of [...this.listeners[kind]]) cb();
  }

  /** A user scroll: the viewport moves and xterm repaints (its render event). */
  scrollTo(viewportY: number): void {
    this.viewportY = viewportY;
    this.fire("render");
  }

  /** Write a `cols x rows` picture of placeholder cells at (absLine, col). */
  picture(id: number, absLine: number, col: number, cols: number, rows: number): void {
    for (let r = 0; r < rows; r += 1) {
      const line = (this.lines[absLine + r] ??= []);
      for (let c = 0; c < cols; c += 1) line[col + c] = { ch: ph(r, c), fg: id };
    }
  }

  text(absLine: number, col: number, s: string): void {
    const line = (this.lines[absLine] ??= []);
    [...s].forEach((ch, i) => {
      line[col + i] = { ch };
    });
  }

  /** ED2/ED3-like repaint: every marker dies (xterm disposes their decorations), lines reset. */
  clearAll(): void {
    for (const m of this.markers) m.dispose();
    for (const d of this.decorations) d.dispose();
    this.lines = [];
  }
}
