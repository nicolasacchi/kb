// The structural slice of an xterm Terminal the Conversation view's pin and
// strip math read. Structural on purpose: terminal/ imports no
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
