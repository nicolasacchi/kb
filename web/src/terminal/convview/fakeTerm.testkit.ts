// CVTRIG test kit: a fake xterm for the trigger / pin / strip tests. It models
// the one xterm behaviour the pin depends on (measured on xterm 6.0.0): a
// scroll issued synchronously inside an onScroll handler is overwritten by the
// outer scroll that is still dispatching.

import type { ConvBuffer, ConvTerm } from "./convTerm";

export class FakeTerm implements ConvTerm {
  viewportY: number;
  baseY: number;
  cursorY = 0;
  type = "normal";
  lines = new Map<number, string>();
  readonly listeners = new Set<() => void>();
  scrollToBottomCalls = 0;
  scrollLinesCalls: number[] = [];
  private depth = 0;

  constructor(
    readonly rows: number,
    baseY: number,
    readonly element?: HTMLElement,
  ) {
    this.baseY = baseY;
    this.viewportY = baseY;
  }

  get length(): number {
    return this.baseY + this.rows;
  }

  get buffer(): { active: ConvBuffer } {
    // eslint-disable-next-line @typescript-eslint/no-this-alias
    const t = this;
    return {
      active: {
        get type() {
          return t.type;
        },
        get viewportY() {
          return t.viewportY;
        },
        get baseY() {
          return t.baseY;
        },
        get cursorY() {
          return t.cursorY;
        },
        get length() {
          return t.length;
        },
        getLine(y: number) {
          const text = t.lines.get(y);
          return text === undefined ? undefined : { translateToString: () => text };
        },
      },
    };
  }

  onScroll(cb: () => void): { dispose(): void } {
    this.listeners.add(cb);
    return { dispose: () => void this.listeners.delete(cb) };
  }

  scrollLines(n: number): void {
    this.scrollLinesCalls.push(n);
    this.move(Math.min(this.baseY, Math.max(0, this.viewportY + n)));
  }

  scrollToBottom(): void {
    this.scrollToBottomCalls += 1;
    this.move(this.baseY);
  }

  /** Output arrives: at the bottom xterm follows; scrolled up it keeps viewportY and still fires. */
  output(n: number): void {
    const follow = this.viewportY === this.baseY;
    this.baseY += n;
    if (follow) this.viewportY = this.baseY;
    this.fire();
  }

  private move(target: number): void {
    this.viewportY = target;
    this.depth += 1;
    this.fire();
    this.depth -= 1;
    // The outermost scroll finishes last and wins: a nested write is lost.
    if (this.depth === 0) this.viewportY = target;
  }

  private fire(): void {
    for (const l of [...this.listeners]) l();
  }

  /**
   * A claude-style prompt box on the live screen: top rule, `typed` lines, bottom
   * rule, footer lines. The measured rule-to-bottom rows are 7 / 8 / 13 for
   * 1 / 3 / 8 typed lines; the cursor sits on the last typed line.
   */
  promptBox(typed: 1 | 3 | 8, ruleChars = 60): number {
    const toBottom = { 1: 7, 3: 8, 8: 13 }[typed];
    const ruleRow = this.rows - toBottom;
    for (let r = 0; r < this.rows; r += 1) this.lines.set(this.baseY + r, `output line ${r}`);
    this.lines.set(this.baseY + ruleRow, "─".repeat(ruleChars));
    for (let k = 1; k <= typed; k += 1) this.lines.set(this.baseY + ruleRow + k, `> typed ${k}`);
    this.lines.set(this.baseY + ruleRow + typed + 1, "─".repeat(ruleChars));
    this.cursorY = ruleRow + typed;
    return ruleRow;
  }
}
