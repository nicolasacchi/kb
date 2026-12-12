// @vitest-environment jsdom
// ALTSCREEN1 - a wheel over the panel's chrome while a full-screen program is up:
// never a dead `scrollLines`; with SGR mouse tracking on it becomes wheel reports.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { registerWheelPanel, type WheelTerm } from "./termWheel";
import type { AltState } from "./altState";

function setup(alt: AltState | undefined) {
  const shell = document.createElement("section");
  shell.className = "kb-termshell";
  shell.innerHTML = `<div class="kb-term"><div class="kb-term__bar"></div><div class="xterm"><div class="xterm-screen"></div></div></div>`;
  document.body.append(shell);
  const panel = shell.querySelector<HTMLElement>(".kb-term")!;
  const bar = shell.querySelector<HTMLElement>(".kb-term__bar")!;
  const scrolled: number[] = [];
  const sent: string[] = [];
  const term: WheelTerm = {
    rows: 24,
    cols: 80,
    element: shell.querySelector<HTMLElement>(".xterm")!,
    scrollLines: (n) => void scrolled.push(n),
    ...(alt ? { altState: () => alt, sendInput: (d: string) => (sent.push(d), true) } : {}),
  };
  const off = registerWheelPanel({ el: panel, scope: shell, term: () => term });
  return { bar, scrolled, sent, off };
}

function wheel(target: Element, deltaY: number): WheelEvent {
  const e = new WheelEvent("wheel", { deltaY, deltaMode: 0, bubbles: true, cancelable: true });
  target.dispatchEvent(e);
  return e;
}

let off: (() => void) | null = null;
beforeEach(() => {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const h = this.classList.contains("xterm-screen") ? 240 : 0;
    return { x: 0, y: 0, left: 0, top: 0, right: 0, bottom: h, width: 0, height: h, toJSON: () => ({}) } as DOMRect;
  });
});
afterEach(() => {
  off?.();
  off = null;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("ALTSCREEN1 chrome wheel on the alternate screen", () => {
  it("without any alt state it still scrolls the buffer (classic path unchanged)", () => {
    const f = setup(undefined);
    off = f.off;
    const e = wheel(f.bar, 30);
    expect(f.scrolled).toEqual([3]);
    expect(e.defaultPrevented).toBe(true);
  });

  it("on the normal screen with the mouse on it still scrolls the buffer", () => {
    const f = setup({ alt: false, mouse: "vt200", sgr: true });
    off = f.off;
    wheel(f.bar, 30);
    expect(f.scrolled).toEqual([3]);
    expect(f.sent).toEqual([]);
  });

  it("on alt with SGR tracking: wheel reports at the grid middle, no scrollLines", () => {
    const f = setup({ alt: true, mouse: "vt200", sgr: true });
    off = f.off;
    const down = wheel(f.bar, 20);
    expect(f.scrolled).toEqual([]);
    expect(f.sent).toEqual(["\x1b[<65;40;12M", "\x1b[<65;40;12M"]);
    expect(down.defaultPrevented).toBe(true);
    wheel(f.bar, -10);
    expect(f.sent.at(-1)).toBe("\x1b[<64;40;12M");
  });

  it("on alt without tracking: a no-op that does not trap the event", () => {
    const f = setup({ alt: true, mouse: "none", sgr: false });
    off = f.off;
    const e = wheel(f.bar, 30);
    expect(f.scrolled).toEqual([]);
    expect(f.sent).toEqual([]);
    expect(e.defaultPrevented).toBe(false);
  });

  it("one wheel event never sends more than the burst cap", () => {
    const f = setup({ alt: true, mouse: "any", sgr: true });
    off = f.off;
    wheel(f.bar, 5000);
    expect(f.sent.length).toBe(8);
  });
});
