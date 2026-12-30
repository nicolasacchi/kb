// ALTSCREEN1 - helpers for the alternate-screen e2e (spa-terminal-stack-alt.spec.ts).
// Kept out of stack.ts (its owner is another unit); everything here sits on top of
// stack.ts's exported helpers.

import type { Page } from "@playwright/test";
import { join } from "node:path";
import { fixtures, scratch, type Harness } from "./stack";

export interface AltOpts {
  /** The program waits for this file before entering the alt screen (so a viewer joins first). */
  gate?: string;
  /** Numbered main-screen lines printed first (a scroll-back to prove main-screen wheel behaviour). */
  history?: number;
  frames2026?: boolean;
  osc52?: string;
  reassertMouse?: boolean;
  /** Ask for every mouse move too (`?1003h`), as the full-screen agents do. */
  anyMotion?: boolean;
  noReset?: boolean;
}

const quote = (s: string): string => `'${s.replace(/'/g, `'\\''`)}'`;

/** The synthetic alt-screen TUI as a pane scenario; the pane stays alive after the program exits. */
export function altHarness(o: AltOpts = {}): Harness {
  const out = scratch("alt");
  const args: string[] = [];
  if (o.gate) args.push("--gate", o.gate);
  if (o.history) args.push("--history", String(o.history));
  if (o.frames2026) args.push("--frames2026");
  if (o.osc52 !== undefined) args.push("--osc52", o.osc52);
  if (o.reassertMouse) args.push("--reassert-mouse");
  if (o.anyMotion) args.push("--any-motion");
  if (o.noReset) args.push("--no-reset");
  return {
    out,
    shell: `python3 -I ${quote(join(fixtures(), "alt_tui.py"))} ${args.map(quote).join(" ")}\nexec sleep 3600\n`,
  };
}

interface TermLike {
  cols: number;
  rows: number;
  paste(s: string): void;
  buffer: {
    active: {
      type: string;
      viewportY: number;
      baseY: number;
      length: number;
      getLine(y: number): { translateToString(trim: boolean): string } | undefined;
    };
  };
}
type Seam = { __kbTerm?: TermLike } | null;

/** The rows the viewer shows on its ACTIVE buffer (alternate while a full-screen program is up). */
export async function readScreen(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const host = document.querySelector("[data-kb-term]") as unknown as Seam;
    const term = host?.__kbTerm;
    if (!term) return [];
    const b = term.buffer.active;
    const rows: string[] = [];
    for (let i = 0; i < term.rows; i += 1) rows.push(b.getLine(b.viewportY + i)?.translateToString(true) ?? "");
    return rows;
  });
}

/** Which buffer the viewer is on, and where its viewport stands. */
export async function bufferInfo(page: Page): Promise<{ type: string; viewportY: number; baseY: number } | null> {
  return page.evaluate(() => {
    const host = document.querySelector("[data-kb-term]") as unknown as Seam;
    const b = host?.__kbTerm?.buffer.active;
    return b ? { type: b.type, viewportY: b.viewportY, baseY: b.baseY } : null;
  });
}

/** The EVT lines the program painted (what it RECEIVED), text after `EVT `. */
export async function evtLines(page: Page): Promise<string[]> {
  return (await readScreen(page)).filter((l) => l.startsWith("EVT ")).map((l) => l.slice(4));
}

/** The program's status row. */
export async function statusRow(page: Page): Promise<string> {
  return (await readScreen(page)).find((l) => l.startsWith("ALT rows=")) ?? "";
}

/** Wait until the screen's box has not moved for 600 ms (a fit after a status line change settles). */
export async function settleLayout(page: Page): Promise<void> {
  let last = "";
  let since = Date.now();
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    const sig = await page.evaluate(() => {
      const b = document.querySelector(".xterm-screen")?.getBoundingClientRect();
      return b ? `${b.left},${b.top},${b.width},${b.height}` : "";
    });
    if (sig !== last) {
      last = sig;
      since = Date.now();
    } else if (Date.now() - since >= 600) return;
    await page.waitForTimeout(100);
  }
}

/** Page coordinates of the middle of a 1-based cell of the viewer's grid. */
export async function cellCenter(page: Page, col: number, row: number): Promise<{ x: number; y: number }> {
  const r = await page.evaluate(() => {
    const host = document.querySelector("[data-kb-term]") as unknown as Seam;
    const term = host?.__kbTerm;
    const screen = document.querySelector(".xterm-screen");
    if (!term || !screen) return null;
    const b = screen.getBoundingClientRect();
    return { left: b.left, top: b.top, width: b.width, height: b.height, cols: term.cols, rows: term.rows };
  });
  if (!r) throw new Error("no terminal on the page");
  return { x: r.left + ((col - 0.5) * r.width) / r.cols, y: r.top + ((row - 0.5) * r.height) / r.rows };
}

/** Send a paste through xterm's own path (bracketed when the program asked for it). */
export async function xtermPaste(page: Page, text: string): Promise<void> {
  await page.evaluate((t) => {
    const host = document.querySelector("[data-kb-term]") as unknown as Seam;
    host?.__kbTerm?.paste(t);
  }, text);
}
