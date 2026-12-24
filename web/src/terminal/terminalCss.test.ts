// FUTERMPOLISH — the layout rules the panel's behaviour relies on, pinned as
// source (jsdom has no layout; the real boxes are measured by the e2e specs).

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");
const css = read("./terminal.css");

function rule(sel: string): string {
  const i = css.indexOf(`${sel} {`);
  if (i < 0) throw new Error(`no rule for ${sel}`);
  return css.slice(i, css.indexOf("}", i));
}

describe("terminal.css", () => {
  it("W2: the inline view is bounded by the window below the app bar, not by 80% of it", () => {
    const view = rule(".kb-term__view");
    expect(view).toMatch(/height:\s*max\(/);
    expect(view).toContain("100dvh");
    expect(view).toContain("--topbar-h");
    expect(view).not.toContain("80dvh");
  });

  it("W2: the panel's top stops under the app bar when scrolled into view", () => {
    expect(rule(".kb-term")).toBeTruthy();
    expect(css).toMatch(/\.kb-term \{\s*scroll-margin-top:/);
  });

  it("W5: the scrollbar sits on the grid's box (the xterm element shrink-wraps its screen), not the host", () => {
    expect(rule(".kb-term__view .xterm")).toContain("width: max-content");
  });

  it("the focus ring is a box of the pane's own above xterm's layers, around the grid and out of the pointer's way", () => {
    const ring = rule(".kb-term--typing .kb-term__pane::after");
    expect(ring).toContain('content: ""');
    expect(ring).toContain("position: absolute");
    expect(ring).toContain("z-index: var(--z-popover)");
    expect(ring).toContain("outline: var(--pad-1) solid var(--accent)");
    expect(ring).toContain("pointer-events: none");
    // Outside the pane's box: an inset ring would cover the first column and the first row of the grid.
    expect(ring).not.toContain("outline-offset");
    // The pane ends at the window's edge in full screen: a frame there would lack its bottom.
    expect(rule('.kb-term:is(:fullscreen, .kb-term--max, [data-kb-reader="full"]) .kb-term__pane::after')).toContain("content: none");
    // An outline on the view or on the xterm element is painted under xterm's own layers.
    expect(css).not.toMatch(/\.kb-term--typing \.kb-term__view[^{]*\{/);
  });
});

describe("BHEAD header css contract", () => {
  it("the chips track shrinks and clips instead of wrapping or growing the row", () => {
    const chips = rule(".kb-term__chips");
    expect(chips).toContain("flex-wrap: nowrap");
    expect(chips).toContain("overflow: hidden");
    expect(chips).toContain("min-width: 0");
    expect(rule(".kb-term__bar")).toContain("flex-wrap: nowrap");
  });

  it("the pulse is removed under prefers-reduced-motion", () => {
    expect(css).toMatch(/prefers-reduced-motion: reduce\) \{\s*\.kb-term__state \.kb-term__dot \{\s*animation: none/);
  });

  it("coarse pointers get 40px header targets", () => {
    const i = css.indexOf("@media (pointer: coarse)");
    expect(i).toBeGreaterThan(0);
    const block = css.slice(i);
    expect(block).toContain("min-height: 40px");
    expect(block).toContain("min-width: 40px");
  });
});

describe("BSTATE state overlay css contract", () => {
  const region = css.slice(css.indexOf("/* BSTATE — the state overlay"));

  it("sits over the pane box, takes no pointer events itself, and the pane adds no size", () => {
    const overlay = rule(".kb-term-state-overlay");
    expect(overlay).toContain("position: absolute");
    expect(overlay).toContain("inset: 0");
    expect(overlay).toContain("pointer-events: none");
    const pane = rule(".kb-term__pane");
    expect(pane).toContain("position: relative");
    expect(pane).not.toMatch(/^\s*(height|width|padding)\s*:/m);
  });

  it("uses tokens only: no hex or rgb colour, no px font size, no z-index literal", () => {
    expect(region).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(region).not.toMatch(/rgba?\(/);
    expect(region).not.toMatch(/font-size:\s*[0-9.]+(px|rem|em)/);
    for (const m of region.matchAll(/font-size:\s*([^;]+);/g)) expect(m[1]).toMatch(/^var\(--fs-/);
    for (const m of region.matchAll(/z-index:\s*([^;]+);/g)) expect(m[1]).toMatch(/^var\(--z-/);
  });

  it("the overlay pulse is switched off under prefers-reduced-motion", () => {
    expect(css).toMatch(/prefers-reduced-motion: reduce\) \{[^@]*\.kb-term-state-overlay__dot \{\s*animation: none/);
  });

  it("the action is a 44px target on coarse pointers", () => {
    expect(css).toMatch(/pointer: coarse\) \{\s*\.kb-term-state-overlay__action \{\s*min-height: 44px/);
  });
});

describe("CVVIEW conversation view css contract", () => {
  const view = read("./convview/convview.css");
  const tsx = read("./convview/ConvView.tsx");
  const viewRule = (sel: string): string => {
    const i = view.indexOf(`${sel} {`);
    if (i < 0) throw new Error(`no rule for ${sel}`);
    return view.slice(i, view.indexOf("}", i));
  };

  it("sits over the pane at --z-float, owns its wheel and never bleeds scroll into the page", () => {
    const root = viewRule(".kb-convview");
    expect(root).toContain("position: absolute");
    expect(root).toContain("z-index: var(--z-float)");
    expect(root).toContain("overflow-y: auto");
    expect(root).toContain("overscroll-behavior: contain");
    expect(viewRule(".kb-convview__scroll")).toContain("overscroll-behavior: contain");
    expect(tsx).toContain("data-kb-wheel-own");
    expect(tsx).toContain("data-kb-convview");
  });

  it("the raw result is bounded to 24rem", () => {
    expect(viewRule(".kb-convview__raw")).toContain("max-height: 24rem");
  });

  it("the divider is 8px", () => {
    expect(viewRule(".kb-convview__divider")).toContain("height: 8px");
  });

  it("uses tokens only: no hex or rgb colour, no px font size, no z-index literal", () => {
    expect(view).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(view).not.toMatch(/rgba?\(/);
    // CVLOOK: the view's text is the terminal's face at the terminal's size (`--kbcv-font-size`,
    // set from the live xterm) and sizes inside it are relative (em); a fixed px/rem size is never allowed.
    expect(view).not.toMatch(/font-size:\s*[0-9.]+(px|rem)/);
    for (const m of view.matchAll(/font-size:\s*([^;]+);/g)) expect(m[1]).toMatch(/^(var\(--fs-|var\(--kbcv-font-size\)|[0-9.]+em$)/);
    for (const m of view.matchAll(/z-index:\s*([^;]+);/g)) expect(m[1]).toMatch(/^var\(--z-/);
  });

  it("the view never sizes the xterm, and places it only while the view is open and not collapsed", () => {
    const rules = view.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{([^{}]*)\}/g);
    let seen = 0;
    for (const [, sel, body] of rules) {
      if (!/\.kb-term__view|\.xterm/.test(sel)) continue;
      seen += 1;
      expect(sel).toMatch(/\.kb-term\[data-kb-reader/);
      expect(sel).toContain(":has(+ .kb-convview:not([data-collapsed]))");
      expect(body).not.toMatch(/(^|[\s;-])(width|height|font-size|transform|zoom|scale)\s*:/);
    }
    expect(seen).toBeGreaterThan(0);
  });
});

describe("DK-TERM-A title bar css contract", () => {
  const desk = read("../styles/desk/terminal.css");
  const section = css.slice(css.indexOf("/* DK-TERM-A - the desktop title bar"));

  it("the bar's height does not depend on its chips: one nowrap row with a control-height floor", () => {
    const bar = rule(".kb-term__bar");
    expect(bar).toContain("flex-wrap: nowrap");
    expect(bar).toContain("min-height: var(--ctl-h)");
    // The chips track never wraps or grows the row, whatever the count (0 or 5 chips).
    const chips = rule(".kb-term__chips");
    expect(chips).toContain("flex-wrap: nowrap");
    expect(chips).toContain("overflow: hidden");
    expect(rule(".kb-term__schip")).toContain("white-space: nowrap");
  });

  it("the title is --fs-md 600 and the chips --fs-xs", () => {
    const harness = rule(".kb-term__harness");
    expect(harness).toContain("font-weight: 600");
    expect(harness).toContain("font-size: var(--fs-md)");
    expect(rule(".kb-term__schip")).toContain("font-size: var(--fs-xs)");
  });

  it("the new desktop classes use tokens only: no colour literal, no px font size, no z-index literal", () => {
    expect(section.length).toBeGreaterThan(100);
    expect(section).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(section).not.toMatch(/rgba?\(/);
    expect(section).not.toMatch(/font-size:\s*[0-9.]+(px|rem|em)/);
    for (const m of section.matchAll(/font-size:\s*([^;]+);/g)) expect(m[1]).toMatch(/^var\(--fs-/);
    for (const m of section.matchAll(/z-index:\s*([^;]+);/g)) expect(m[1]).toMatch(/^var\(--z-/);
  });

  it("a panel in a scrolling page reserves its real chrome under the app bar (4 x pad-3), and the desktop sheet sets no second view height", () => {
    expect(rule(".kb-term__view")).toContain("var(--pad-3) * 4)");
    const deskRules = desk.replace(/\/\*[\s\S]*?\*\//g, "");
    expect(deskRules).not.toContain(".kb-term__view");
    expect(desk).not.toMatch(/#[0-9a-fA-F]{3,8}\b|rgba?\(/);
  });

  it("the switcher's icon trigger is one control high inside the desktop bar, so the bar never changes height", () => {
    const r = rule(".kb-term__bar .kb-term-switcher__btn--icon");
    expect(r).toContain("height: var(--ctl-h)");
    expect(r).toContain("min-height: var(--ctl-h)");
    expect(r).not.toContain("--touch-min");
  });

  it("Jump to latest is an overlay: no row appears under the view when the terminal scrolls up", () => {
    const r = rule(".kb-term__jump");
    expect(r).toContain("position: absolute");
    expect(r).toContain("z-index: var(--z-float)");
    expect(r).not.toContain("align-self");
  });

  it("nothing sits under the view but the panel's border: no bottom padding, in the normal state or maximised", () => {
    expect(rule(".kb-term")).toMatch(/padding:\s*var\(--pad-2\) var\(--pad-2\) 0;/);
    const max = rule(".kb-term--max");
    expect(max).toMatch(/padding-bottom:\s*env\(safe-area-inset-bottom, 0\);/);
    // The other three sides keep their pad.
    for (const side of ["top", "right", "left"]) expect(max).toMatch(new RegExp(`padding-${side}:\\s*calc\\(var\\(--pad-2\\) \\+ env\\(`));
  });

  it("the status sentence is an overlay that takes no room: a zero-height anchor whose margin gives back the gap, with or without a sentence", () => {
    const r = rule(".kb-term__status");
    expect(r).toContain("height: 0");
    expect(r).toContain("margin-bottom: calc(-1 * var(--pad-2))");
    expect(r).toContain("flex: none");
    expect(r).toContain("pointer-events: none");
    // The panel's gap is the one the margin cancels.
    expect(rule(".kb-term")).toContain("gap: var(--pad-2)");
    // No state of the anchor has other layout: a sentence coming or going moves nothing.
    expect(css).not.toMatch(/\.kb-term__status(:empty|\[[^\]]*\])\s*\{/);
    // The sentence itself is out of flow, inside the pane's width, at most three lines.
    const text = rule(".kb-term__status-text");
    expect(text).toContain("position: absolute");
    expect(text).toMatch(/max-width:\s*calc\(100% - /);
    expect(text).toContain("line-clamp: 3");
    expect(text).toContain("overflow-wrap: anywhere");
    expect(text).not.toContain("nowrap");
  });

  it("the status sentence has an edge of its own and keeps off the controls under it", () => {
    // The quiet rule can equal the background the chip lies on.
    expect(rule(".kb-term__status-text")).toContain("border: 1px solid var(--rule-hi)");
    // With the conversation view open: below that view's bar, where its Close is.
    expect(rule(".kb-term:has(.kb-term__pane .kb-convview) .kb-term__status-text")).toMatch(/top:\s*calc\(var\(--kb-term-conv-head\)/);
    expect(rule(".kb-term__status")).toMatch(/--kb-term-conv-head:\s*calc\(var\(--ctl-h\) \+ var\(--pad-2\) \+ 1px\)/);
    // With the icon guide open: the other corner, over the guide, short of its close button.
    const besideGuide = rule(".kb-term__status:has(+ .kb-term__guide) .kb-term__status-text");
    expect(besideGuide).toContain("right: auto");
    expect(besideGuide).toContain("left: var(--pad-2)");
    expect(besideGuide).toMatch(/max-width:\s*calc\(100% - var\(--pad-2\) \* 4 - var\(--ctl-h\)\)/);
    expect(rule(".kb-term__status:has(+ .kb-term__guide)")).toContain("z-index: var(--z-popover-hi)");
    expect(rule(".kb-term__guide")).toContain("z-index: var(--z-popover)");
  });

  it("xterm's scrollbar stands in a gutter beside the screen, as wide as the fit says", () => {
    expect(rule(".kb-term__view .xterm-scrollable-element")).toContain("padding-right: var(--kb-term-gutter, 0px)");
    expect(rule(".kb-term__view .xterm")).toContain("width: max-content");
  });

  it("the status sentence is over everything the pane holds (the conversation view too) and under the bar's menus", () => {
    // The pane is a stacking context, so the conversation view's --z-float stays inside it.
    expect(rule(".kb-term__pane")).toContain("isolation: isolate");
    expect(read("./convview/convview.css")).toMatch(/\.kb-convview\s*\{[^}]*z-index:\s*var\(--z-float\)/);
    expect(rule(".kb-term__status")).toContain("z-index: var(--z-bar)");
    expect(rule(".kb-term__more-body")).toContain("z-index: var(--z-popover)");
    const z = (name: string): number => Number(new RegExp(`--z-${name}:\\s*(\\d+)`).exec(read("../../../ui/src/tokens.css"))?.[1]);
    expect(z("bar")).toBeGreaterThan(0);
    expect(z("bar")).toBeLessThan(z("popover"));
    expect(z("popover")).toBeLessThan(z("float"));
  });

  it("under reduced motion the boxes the fit measures take a new size at once (no near-zero transition holds it back)", () => {
    const i = css.indexOf(".kb-term,\n  .kb-term__status,");
    expect(i).toBeGreaterThan(0);
    const block = css.slice(css.lastIndexOf("@media", i), css.indexOf("}", i));
    expect(block).toContain("prefers-reduced-motion: reduce");
    for (const sel of [".kb-term__pane", ".kb-term__view", ".kb-term__view .xterm-screen"]) expect(block).toContain(sel);
    expect(block).toContain("transition: none !important");
  });

  it("under reduced motion xterm's own glyph measure reads the font size it just set, on every panel (the DOM renderer's letter spacing depends on it)", () => {
    const i = css.indexOf(".kb-term,\n  .kb-term__status,");
    const block = css.slice(css.lastIndexOf("@media", i), css.indexOf("}", i));
    // The class names are xterm's own (WidthCache, CharSizeService): not scoped to the desktop view, so the phone panel is covered.
    expect(block).toMatch(/\n {2}\.xterm-width-cache-measure-container,/);
    expect(block).toMatch(/\n {2}\.xterm-char-measure-element \{/);
    const src = (rel: string): string => read(`../../node_modules/@xterm/xterm/src/browser/${rel}`);
    expect(src("renderer/dom/WidthCache.ts")).toContain("'xterm-width-cache-measure-container'");
    expect(src("renderer/dom/WidthCache.ts")).toContain("'xterm-char-measure-element'");
    expect(src("services/CharSizeService.ts")).toContain("'xterm-char-measure-element'");
  });

  it("the old Find row is gone as a layout row of the panel (Find lives in the bar)", () => {
    expect(read("./TerminalPanel.tsx")).not.toContain("kb-term__findbar");
  });
});
