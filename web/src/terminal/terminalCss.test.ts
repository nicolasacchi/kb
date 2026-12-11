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

  it("W5: the focus ring and the scrollbar sit on the grid's box (the xterm element shrink-wraps its screen), not the host", () => {
    expect(rule(".kb-term__view .xterm")).toContain("width: max-content");
    const typing = rule(".kb-term--typing .kb-term__view .xterm");
    expect(typing).toContain("outline");
    expect(css).not.toMatch(/\.kb-term--typing \.kb-term__view \{/);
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

  it("the panel adds no CSS transform or size to the xterm host for the view", () => {
    const rules = view.replace(/\/\*[\s\S]*?\*\//g, "");
    expect(rules).not.toMatch(/\.kb-term__view/);
    expect(rules).not.toMatch(/\.xterm/);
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

  it("the desktop sheet gives the freed shell-bar row back to the view, only under data-toolbar=header and never in full screen", () => {
    expect(desk).toContain('.kb-termshell[data-toolbar="header"] .kb-term:not(.kb-term--max) .kb-term__view');
    expect(desk).toMatch(/--pad-3\) \* 6\)/);
    expect(desk).not.toMatch(/#[0-9a-fA-F]{3,8}\b|rgba?\(/);
    // The shared reservation stays 8 x pad-3 for every other host.
    expect(rule(".kb-term__view")).toContain("var(--pad-3) * 8");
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

  it("the old Find row is gone as a layout row of the panel (Find lives in the bar)", () => {
    expect(read("./TerminalPanel.tsx")).not.toContain("kb-term__findbar");
  });
});
