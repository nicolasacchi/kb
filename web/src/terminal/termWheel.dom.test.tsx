// @vitest-environment jsdom
// SCROLLPIN - a wheel over the terminal column's chrome scrolls the terminal;
// xterm's own element and any region with its own scroll are left alone.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isOptOut, pickPanel, registerWheelPanel, shouldBlockTouch, type WheelTerm } from "./termWheel";

interface Fake {
  shell: HTMLElement;
  panel: HTMLElement;
  bar: HTMLElement;
  gap: HTMLElement;
  xterm: HTMLElement;
  rail: HTMLElement;
  railList: HTMLElement;
  term: WheelTerm & { calls: number[] };
}

function fake(id: string): Fake {
  const shell = document.createElement("section");
  shell.className = "kb-termshell";
  shell.innerHTML = `
    <div class="kb-term" id="${id}">
      <div class="kb-term__bar"></div>
      <div class="kb-term__pane"><div class="kb-term__view"><div class="xterm"><div class="xterm-screen"></div></div></div></div>
      <div class="kb-term__gap"></div>
    </div>
    <aside class="kb-termshell__rail"><ul class="list"></ul></aside>`;
  document.body.append(shell);
  const q = (s: string): HTMLElement => shell.querySelector<HTMLElement>(s)!;
  const calls: number[] = [];
  const xterm = q(".xterm");
  const term = { rows: 24, element: xterm, scrollLines: (n: number) => void calls.push(n), calls };
  return { shell, panel: q(".kb-term"), bar: q(".kb-term__bar"), gap: q(".kb-term__gap"), xterm, rail: q(".kb-termshell__rail"), railList: q(".list"), term };
}

function wheel(target: Element, deltaY: number, deltaMode = 0): WheelEvent {
  const e = new WheelEvent("wheel", { deltaY, deltaMode, bubbles: true, cancelable: true });
  target.dispatchEvent(e);
  return e;
}

let offs: Array<() => void> = [];
beforeEach(() => {
  // 10 px per row: the screen is 240 px tall for 24 rows.
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const h = this.classList.contains("xterm-screen") ? 240 : 0;
    return { x: 0, y: 0, left: 0, top: 0, right: 0, bottom: h, width: 0, height: h, toJSON: () => ({}) } as DOMRect;
  });
});
afterEach(() => {
  for (const o of offs) o();
  offs = [];
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("wheel routing", () => {
  it("scrolls the terminal for a wheel over the bar and the gap, and prevents the page default", () => {
    const f = fake("a");
    offs.push(registerWheelPanel({ el: f.panel, scope: f.shell, term: () => f.term }));
    const e = wheel(f.bar, 30);
    expect(f.term.calls).toEqual([3]);
    expect(e.defaultPrevented).toBe(true);
    const g = wheel(f.gap, -20);
    expect(f.term.calls).toEqual([3, -2]);
    expect(g.defaultPrevented).toBe(true);
  });

  it("leaves xterm's own element to xterm", () => {
    const f = fake("a");
    offs.push(registerWheelPanel({ el: f.panel, scope: f.shell, term: () => f.term }));
    const e = wheel(f.xterm.querySelector(".xterm-screen")!, 30);
    expect(f.term.calls).toEqual([]);
    expect(e.defaultPrevented).toBe(false);
  });

  it("does not touch a rail list that scrolls on its own, nor the rail itself", () => {
    const f = fake("a");
    offs.push(registerWheelPanel({ el: f.panel, scope: f.shell, term: () => f.term }));
    Object.defineProperty(f.railList, "scrollHeight", { value: 500 });
    Object.defineProperty(f.railList, "clientHeight", { value: 100 });
    f.railList.style.overflowY = "auto";
    expect(wheel(f.railList, 40).defaultPrevented).toBe(false);
    expect(wheel(f.rail, 40).defaultPrevented).toBe(false);
    expect(f.term.calls).toEqual([]);
  });

  it("routes to the panel under the pointer, else the focused one", () => {
    const a = fake("a");
    const b = fake("b");
    offs.push(registerWheelPanel({ el: a.panel, scope: a.shell, term: () => a.term }));
    offs.push(registerWheelPanel({ el: b.panel, scope: b.shell, term: () => b.term }));
    wheel(b.bar, 10);
    expect(b.term.calls).toEqual([1]);
    expect(a.term.calls).toEqual([]);
    // The shell's own padding is in b's scope but outside any panel: the focused panel wins.
    const input = document.createElement("input");
    a.panel.append(input);
    input.focus();
    const panels = [
      { el: a.panel, scope: a.shell, term: () => a.term, remainder: 0 },
      { el: b.panel, scope: b.shell, term: () => b.term, remainder: 0 },
    ];
    expect(pickPanel(panels, a.shell, 0, 0, document.activeElement)?.el).toBe(a.panel);
    expect(pickPanel(panels, document.body, 0, 0, null)).toBeNull();
  });

  it("stops listening after the last panel unregisters", () => {
    const f = fake("a");
    const off = registerWheelPanel({ el: f.panel, scope: f.shell, term: () => f.term });
    off();
    expect(wheel(f.bar, 30).defaultPrevented).toBe(false);
    expect(f.term.calls).toEqual([]);
  });

  it("carries the remainder between events", () => {
    const f = fake("a");
    offs.push(registerWheelPanel({ el: f.panel, scope: f.shell, term: () => f.term }));
    wheel(f.bar, 6);
    wheel(f.bar, 6);
    expect(f.term.calls).toEqual([1]);
  });

  it("moves the distance xterm moves for the same notch: 50 px a tick, not the browser's pixel delta", () => {
    const f = fake("a");
    offs.push(registerWheelPanel({ el: f.panel, scope: f.shell, term: () => f.term }));
    // A real browser wheel event: deltaY 100 for the notch, 120 `wheelDelta` units. Rows are 10 px.
    const notch = (deltaY: number): WheelEvent => {
      const e = new WheelEvent("wheel", { deltaY, deltaMode: 0, bubbles: true, cancelable: true });
      Object.defineProperty(e, "wheelDeltaY", { value: (-deltaY * 120) / 100 });
      f.bar.dispatchEvent(e);
      return e;
    };
    expect(notch(100).defaultPrevented).toBe(true);
    notch(100);
    notch(-100);
    // 5 lines a notch (50 px), where the raw delta would have been 10.
    expect(f.term.calls).toEqual([5, 5, -5]);
  });

  it("a wheel over a picture belongs to xterm like any other wheel over the grid", () => {
    const f = fake("a");
    offs.push(registerWheelPanel({ el: f.panel, scope: f.shell, term: () => f.term }));
    const screen = f.xterm.querySelector(".xterm-screen")!;
    screen.innerHTML = `<div class="kbgfx-overlay"><div class="kbgfx-clip"><img class="kbgfx-img" alt=""></div></div>`;
    const e = wheel(screen.querySelector(".kbgfx-img")!, 30);
    // Not taken here and not cancelled: it reaches xterm's own scroller.
    expect(f.term.calls).toEqual([]);
    expect(e.defaultPrevented).toBe(false);
  });
});

describe("opt-outs and the phone touch guard", () => {
  it("treats dialogs, inputs and overflowing scrollers as own-scroll regions", () => {
    const root = document.createElement("div");
    root.innerHTML = `<div role="dialog"><p class="d"></p></div><textarea class="t"></textarea><div class="plain"></div><div class="x" style="overflow-x:auto"></div>`;
    document.body.append(root);
    const q = (s: string): Element => root.querySelector(s)!;
    expect(isOptOut(q(".d"), root)).toBe(true);
    expect(isOptOut(q(".t"), root)).toBe(true);
    expect(isOptOut(q(".plain"), root)).toBe(false);
    Object.defineProperty(q(".x"), "scrollWidth", { value: 400 });
    Object.defineProperty(q(".x"), "clientWidth", { value: 100 });
    expect(isOptOut(q(".x"), root, "y")).toBe(false);
    expect(isOptOut(q(".x"), root, "both")).toBe(true);
  });

  it("blocks a touch that starts on the chrome but not in the viewport or a read scroller", () => {
    const root = document.createElement("div");
    root.innerHTML = `<div class="bar"></div><div data-kb-term-viewport=""><span class="v"></span></div><div class="kb-term-read__scroll"><p class="r"></p></div>`;
    document.body.append(root);
    const q = (s: string): Element => root.querySelector(s)!;
    expect(shouldBlockTouch(q(".bar"), root)).toBe(true);
    expect(shouldBlockTouch(q(".v"), root)).toBe(false);
    expect(shouldBlockTouch(q(".r"), root)).toBe(false);
    expect(shouldBlockTouch(null, root)).toBe(false);
  });
});
