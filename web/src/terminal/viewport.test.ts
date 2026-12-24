// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scrollPanelIntoView } from "./viewport";

interface Scroller {
  el: HTMLElement;
  top: number;
  behaviors: string[];
}

/** An element that scrolls: `at` is its own top (px) with every scroller around it at zero. */
function scroller(at: number, height: number, content: number, inside: Scroller | null): Scroller {
  const el = document.createElement("div");
  const s: Scroller = { el, top: 0, behaviors: [] };
  el.style.overflowY = "auto";
  Object.defineProperties(el, {
    clientHeight: { value: height },
    scrollHeight: { value: content },
    scrollTop: { get: () => s.top },
    scrollTo: {
      value: (o: { top: number; behavior: string }) => {
        s.top = o.top;
        s.behaviors.push(o.behavior);
      },
    },
  });
  el.getBoundingClientRect = () => new DOMRect(0, at - (inside?.top ?? 0), 800, height);
  (inside?.el ?? document.body).append(el);
  return s;
}

/** The panel, `at` px down the window with every scroller at zero. */
function panel(at: number, around: Scroller[]): HTMLElement {
  const el = document.createElement("div");
  el.style.setProperty("scroll-margin-top", "8px");
  el.getBoundingClientRect = () => new DOMRect(0, at - around.reduce((sum, s) => sum + s.top, 0), 800, 400);
  // Chromium starts the next Tab from the element this is called on.
  el.scrollIntoView = vi.fn();
  around.at(-1)!.el.append(el);
  return el;
}

beforeEach(() => {
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
});
afterEach(() => {
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

describe("scrollPanelIntoView", () => {
  it("brings the panel's top, less its scroll margin, to the top of its scroller, and leaves the Tab start alone", () => {
    const view = scroller(44, 700, 3000, null);
    const el = panel(544, [view]);
    scrollPanelIntoView(el);
    expect(view.top).toBe(492);
    expect(el.getBoundingClientRect().top).toBe(44 + 8);
    expect(el.scrollIntoView).not.toHaveBeenCalled();
    // It is there already: nothing moves.
    scrollPanelIntoView(el);
    expect(view.behaviors).toEqual(["smooth"]);
  });

  it("goes no further than the scroller can, at either end", () => {
    const low = scroller(44, 700, 1000, null);
    scrollPanelIntoView(panel(900, [low]));
    expect(low.top).toBe(300);
    const high = scroller(44, 700, 3000, null);
    high.top = 30;
    // The margin does not fit above a panel that is first in its scroller.
    scrollPanelIntoView(panel(44, [high]));
    expect(high.top).toBe(0);
  });

  it("an inner scroller with too little room leaves the rest to the one around it", () => {
    const outer = scroller(0, 700, 3000, null);
    const inner = scroller(600, 500, 520, outer);
    const el = panel(700, [outer, inner]);
    scrollPanelIntoView(el);
    expect([inner.top, outer.top]).toEqual([20, 672]);
    expect(el.getBoundingClientRect().top).toBe(8);
  });

  it("is animated, except under reduced motion and for a Fit, which measures straight after", () => {
    const view = scroller(0, 700, 3000, null);
    const el = panel(500, [view]);
    scrollPanelIntoView(el);
    view.top = 0;
    scrollPanelIntoView(el, { instant: true });
    view.top = 0;
    vi.stubGlobal("matchMedia", () => ({ matches: true }));
    scrollPanelIntoView(el);
    expect(view.behaviors).toEqual(["smooth", "auto", "auto"]);
  });

  it("moves nothing that does not scroll, and nothing for a panel that covers the window", () => {
    const view = scroller(0, 700, 3000, null);
    view.el.style.overflowY = "visible";
    const el = panel(500, [view]);
    scrollPanelIntoView(el);
    view.el.style.overflowY = "auto";
    el.style.position = "fixed";
    scrollPanelIntoView(el);
    expect(view.behaviors).toEqual([]);
  });
});
