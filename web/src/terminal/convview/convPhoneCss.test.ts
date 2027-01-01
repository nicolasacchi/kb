// PHUICONV - the phone stylesheet contract, pinned as source (jsdom has no layout; the real boxes are
// measured by the layout probe, tests/e2e/spa-terminal-phone-layout-probe.spec.ts). Every rule here is
// scoped to the phone view, so the desktop view is untouched by construction.

import { describe, expect, it } from "vitest";

const nodeFs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
const dir = decodeURIComponent(new URL("./", import.meta.url).pathname);
const raw = nodeFs.readFileSync(dir + "convphone.css", "utf8");
const css = raw.replace(/\/\*[\s\S]*?\*\//g, "");

/** The declaration block of the FIRST rule whose selector list is exactly `sel`. */
function block(sel: string): string {
  const at = css.indexOf(`${sel} {`);
  expect(at, `rule ${sel}`).toBeGreaterThanOrEqual(0);
  return css.slice(at, css.indexOf("}", at));
}

describe("convphone.css", () => {
  it("scopes every selector to the phone view", () => {
    for (const rule of css.split("}")) {
      const sel = rule.split("{")[0].trim();
      if (sel === "" || sel.startsWith("@")) continue;
      // A comma inside :is() or :not() does not start another selector.
      for (const one of sel.split(/,(?![^()]*\))/)) expect(one.trim(), one).toContain("[data-phone]");
    }
  });

  it("carries no colour literal and no z-index number", () => {
    expect(/#[0-9a-fA-F]{3,8}\b/.test(css)).toBe(false);
    expect(/rgba?\(/.test(css)).toBe(false);
    expect(/z-index:\s*\d/.test(css)).toBe(false);
  });

  it("the toolbar is one 44 px row; a kind chip is a 48x44 cell around a 32 px pill; counts come from data-count", () => {
    expect(block(".kb-convview[data-phone]:not([data-compact]) .kb-convview__bar")).toContain("height: var(--touch-min)");
    const chip = block(".kb-convview[data-phone] .kb-convview__chip--kind");
    expect(chip).toContain("width: 48px");
    expect(chip).toContain("height: var(--touch-min)");
    // 44 px cell, 6 px inset top and bottom: a 32 px pill.
    expect(block(".kb-convview[data-phone] .kb-convview__chip--kind::before")).toContain("inset: 6px 4px");
    expect(css).toMatch(/\.kb-convview__count::after[^{]*\{[^}]*content:\s*attr\(data-count\)/);
    // Pressed: a 2 px underline.
    const pressed = block('.kb-convview[data-phone] .kb-convview__chip--kind[aria-pressed="true"]::after');
    expect(pressed).toContain("height: 2px");
  });

  const TOUCH = 44;

  it("fits 360 with five chips and no control under the touch minimum (44 + 5 x 44 + 44 + 44 = 352 px); 390 keeps 48 px chips", () => {
    // The normal bar has no inline padding and no gap: the row is the whole view width.
    const bar = block(".kb-convview[data-phone]:not([data-compact]) .kb-convview__bar");
    expect(bar).toContain("padding: 0");
    expect(bar).toContain("gap: 0");
    // CVRICH1: a cell is 48 px where the row has room and never narrower than the touch minimum.
    const chip = block(".kb-convview[data-phone] .kb-convview__chip--kind");
    expect(chip).toContain("flex: 0 1 48px");
    expect(chip).toContain("min-width: var(--touch-min)");
    expect(chip).not.toMatch(/min-width:\s*\d/);
    // Only the chip strip gives way; the buttons never narrow.
    expect(block(".kb-convview[data-phone] .kb-convview__chips")).toContain("flex: 0 1 auto");
    expect(block(".kb-convview[data-phone] .kb-convview__findslot")).toContain("flex: 1 0 auto");
    const buttons = 3 * TOUCH;
    // 360: the narrowest row fits, and the five cells share 228 px (45.6 each).
    expect(buttons + 5 * TOUCH).toBeLessThanOrEqual(360);
    expect((360 - buttons) / 5).toBeGreaterThanOrEqual(TOUCH);
    // 390: all five cells keep their full 48 px (132 + 240 = 372).
    expect(buttons + 5 * 48).toBeLessThanOrEqual(390);
  });

  it("compact: the bar's inline padding gives way first, 8 px down to 4 px a side, so five chips fit 360", () => {
    const bar = block(".kb-convview[data-phone][data-compact] .kb-convview__bar");
    expect(bar).toContain("padding-inline: clamp(var(--pad-1), calc((100% - 3 * 40px - 5 * 48px - 3 * var(--pad-1)) / 2), var(--pad-2))");
    // The compact buttons are 40 px, the bar's gap is 4 px (three gaps), --pad-1 is 4 px and --pad-2 is 8 px.
    const full = 3 * 40 + 5 * 48 + 3 * 4;
    const pad = (view: number): number => Math.min(8, Math.max(4, (view - full) / 2));
    // 360: 4 + 120 + 5 x 44 + 12 + 4 = 360.
    expect(pad(360)).toBe(4);
    expect(2 * pad(360) + 3 * 40 + 5 * TOUCH + 3 * 4).toBeLessThanOrEqual(360);
    // 390: 8 px a side and 48 px chips, as before (8 + 372 + 8 = 388).
    expect(pad(390)).toBe(8);
    expect(2 * pad(390) + full).toBeLessThanOrEqual(390);
  });

  it("the banner is 28 px and the footer 24 px, both one line, and neither can show in compact mode", () => {
    expect(block(".kb-convview[data-phone]")).toContain("--kbcv-banner-h: 28px");
    expect(block(".kb-convview[data-phone]")).toContain("--kbcv-footer-h: 24px");
    const banner = block(".kb-convview[data-phone]:not([data-compact]) .kb-convview__banner");
    expect(banner).toContain("height: var(--kbcv-banner-h)");
    expect(banner).toContain("white-space: nowrap");
    const footer = block(".kb-convview[data-phone]:not([data-compact]) .kb-convview__footer--phone");
    expect(footer).toContain("height: var(--kbcv-footer-h)");
    expect(block(".kb-convview[data-phone] .kb-convview__foottext")).toContain("text-overflow: ellipsis");
    // Chrome budget: 44 + 24 = 68 (<= 80), and 68 + 28 = 96 (<= 108) with the banner.
    expect(44 + 24).toBeLessThanOrEqual(80);
    expect(44 + 24 + 28).toBeLessThanOrEqual(108);
  });

  it("Latest floats: a 44 px circle over the bottom centre, no animation under reduced motion", () => {
    const latest = block(".kb-convview[data-phone] .kb-convview__latest--float");
    expect(latest).toContain("position: absolute");
    expect(latest).toContain("width: var(--touch-min)");
    expect(latest).toContain("height: var(--touch-min)");
    expect(latest).toContain("animation: kb-convview-in 120ms");
    const rm = css.slice(css.indexOf("@media (prefers-reduced-motion: reduce)"));
    expect(rm).toContain(".kb-convview__latest--float");
    expect(rm).toContain("animation: none");
  });

  it("the turn list has 12 px sides, no right gutter, and a 44 px floated copy cell", () => {
    expect(block(".kb-convview[data-phone]")).toContain("--kbcv-side: var(--pad-2h)");
    expect(block(".kb-convview[data-phone] .kb-convview__turn")).toContain("padding-right: 0");
    const head = block(".kb-convview[data-phone] .kb-convview__turnhead");
    expect(head).toContain("float: right");
    expect(head).toContain("width: var(--touch-min)");
    expect(head).toContain("height: var(--touch-min)");
    expect(head).toContain("opacity: 1");
    // Over the positioned items beside it, or they take its taps.
    expect(head).toContain("position: relative");
    expect(head).toContain("inset: auto");
    const copy = block(".kb-convview[data-phone] .kb-convview__copy");
    expect(copy).toContain("width: var(--touch-min)");
    expect(copy).toContain("height: var(--touch-min)");
  });

  it("a fold run and the output disclosure are 44 px rows; a code block's head is a row above the code", () => {
    expect(block(".kb-convview[data-phone] .kb-convview__fold--run")).toContain("min-height: var(--touch-min)");
    expect(block(".kb-convview[data-phone] .kb-convview__disc")).toContain("min-height: var(--touch-min)");
    expect(block(".kb-convview[data-phone] .kb-cvmd__codehead")).not.toContain("position: absolute");
    expect(css).not.toContain(".kb-convview[data-phone] .kb-cvmd__copywrap");
    expect(block(".kb-convview[data-phone] .kb-cvmd__copy")).toContain("height: var(--touch-min)");
    expect(css).toContain("mask-image: linear-gradient(to right");
  });

  it("the base stylesheet declares the side-padding variable the phone narrows", () => {
    const base = nodeFs.readFileSync(dir + "convview.css", "utf8");
    expect(base).toMatch(/--kbcv-side:\s*var\(--pad-3\)/);
    expect(base).toMatch(/\.kb-convview__scroll\s*\{[^}]*padding:\s*var\(--pad-2\) var\(--kbcv-side\)/);
  });

  it("an in-text chip's hit box grows horizontally only, so it never overlaps a chip on the next line", () => {
    const hit = block(".kb-convview[data-phone] .kb-convview__item button.kb-convview__chip::after");
    // One rule serves both chip kinds (a selector list ending in the button form).
    expect(css).toContain(".kb-convview__item .kb-convview__chip--go::after,");
    for (const b of [hit]) {
      expect(b).toContain("top: 0");
      expect(b).toContain("bottom: 0");
      expect(b).toContain("left: -8px");
      expect(b).toContain("right: -8px");
      expect(b).not.toContain("height: var(--touch-min)");
      expect(b).not.toContain("min-height");
      expect(b).not.toContain("translateY(-50%)");
    }
  });

  it("From here is a finger wide and high, readable, and gives the text its own room (WAYS-BUTTON)", () => {
    const from = block(".kb-convview[data-phone] .kb-convview__from");
    expect(from).toContain("min-width: var(--touch-min)");
    expect(from).toContain("min-height: var(--touch-min)");
    // The dim ink on the prompt's band is measured in convContrast.test.ts.
    expect(from).toContain("color: var(--kbcv-dim)");
    const head = block(".kb-convview[data-phone] .kb-convview__turn--from > .kb-convview__turnhead");
    expect(head).toContain("width: auto");
  });
});
