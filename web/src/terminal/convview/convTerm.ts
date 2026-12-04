// CVTRIG - the structural slice of an xterm Terminal the Conversation view's
// trigger, pin and strip math read. Structural on purpose: terminal/ imports no
// `@xterm/*` outside the lazy panel (no-static-xterm.test.ts), and a fake term
// in a test is a plain object.

export interface ConvLine {
  translateToString(trimRight?: boolean): string;
}

export interface ConvBuffer {
  /** "normal" | "alternate". */
  readonly type: string;
  readonly viewportY: number;
  readonly baseY: number;
  readonly cursorY: number;
  readonly length: number;
  getLine(y: number): ConvLine | undefined;
}

export interface ConvTerm {
  readonly rows: number;
  readonly element?: HTMLElement | undefined;
  readonly buffer: { readonly active: ConvBuffer };
  onScroll(cb: () => void): { dispose(): void };
  scrollToBottom(): void;
  scrollLines(n: number): void;
}

export interface Rect {
  top: number;
  height: number;
  left?: number;
  width?: number;
}

/** Any of raw / ineligible / blocked / stale true, or harnessOk false, turns auto-open off. */
export interface ConvGates {
  raw: boolean;
  ineligible: boolean;
  blocked: boolean;
  stale: boolean;
  harnessOk: boolean;
}

export function gatesAllowAutoOpen(g: ConvGates): boolean {
  return !g.raw && !g.ineligible && !g.blocked && !g.stale && g.harnessOk;
}
