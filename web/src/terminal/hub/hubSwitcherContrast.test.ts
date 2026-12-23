// HUBSWITCH - the switcher column's text and focus-ring contrast, MEASURED from the shipped theme tokens:
// each declaration is read from hubSwitcher.css, resolved to the token it names, and the WCAG ratio is
// computed per theme. A rule moved back to a quieter ink, or a theme token that drifts, fails here.
// Node environment (it reads source files), like hubCss.test.ts.

import { describe, expect, it } from "vitest";

interface NodeFs {
  readFileSync(path: string, enc: "utf8"): string;
}
// The web tsconfig has no Node types; this is the one Node call the file makes.
const node = globalThis as unknown as { process: { getBuiltinModule(id: "node:fs"): NodeFs } };
const fs = node.process.getBuiltinModule("node:fs");
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");

// Forced colours paint with the system's colours, which no theme sets: that block is not measured.
const css = read("../../styles/hubSwitcher.css")
  .replace(/\/\*[\s\S]*?\*\//g, "")
  .replace(/@media \(forced-colors: active\) \{[\s\S]*?\n\}/g, "");
const themes = read("../../../../ui/src/themes/themes.gen.css");

/** The four themes the app ships as its two families, light and dark. */
const THEMES = ["kb-classic-dark", "kb-classic-light", "solarized-dark", "solarized-light"] as const;

type Rgb = readonly [number, number, number];
interface Colour {
  rgb: Rgb;
  alpha: number;
}

/** The value of `prop` in the last rule of hubSwitcher.css that lists exactly `selector`. */
function decl(selector: string, prop: string): string {
  let found: string | null = null;
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (!m[1].split(",").some((s) => s.trim() === selector)) continue;
    for (const d of m[2].split(";")) {
      const at = d.indexOf(":");
      if (at !== -1 && d.slice(0, at).trim() === prop) found = d.slice(at + 1).trim();
    }
  }
  if (found === null) throw new Error(`hubSwitcher.css: no "${prop}" in a rule for "${selector}"`);
  return found;
}

/** The token a `var(--x)` (or an outline shorthand ending in one) names. */
function tokenOf(value: string): string {
  const m = /var\((--[a-z0-9-]+)\)/.exec(value);
  if (!m) throw new Error(`not a token: "${value}"`);
  return m[1];
}

function themeTokens(theme: string): Map<string, string> {
  const start = themes.indexOf(`[data-kbc-theme="${theme}"] {`);
  if (start === -1) throw new Error(`no theme ${theme}`);
  const block = themes.slice(start, themes.indexOf("}", start));
  return new Map([...block.matchAll(/(--[a-z0-9-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
}

function parse(value: string): Colour {
  const hex = /^#([0-9a-f]{6})$/i.exec(value);
  if (hex) {
    const n = Number.parseInt(hex[1], 16);
    return { rgb: [(n >> 16) & 255, (n >> 8) & 255, n & 255], alpha: 1 };
  }
  const fn = /^rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)\s*(?:,\s*([\d.]+)\s*)?\)$/.exec(value);
  if (fn) return { rgb: [Number(fn[1]), Number(fn[2]), Number(fn[3])], alpha: fn[4] === undefined ? 1 : Number(fn[4]) };
  throw new Error(`unreadable colour "${value}"`);
}

function luminance([r, g, b]: Rgb): number {
  const lin = (c: number): number => (c / 255 <= 0.03928 ? c / 255 / 12.92 : ((c / 255 + 0.055) / 1.055) ** 2.4);
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

/** A theme's `ratio(a, b)`: the WCAG contrast of two tokens, each painted over the page ground first. */
function palette(theme: string): { ratio: (a: string, b: string) => number } {
  const tokens = themeTokens(theme);
  const raw = (token: string): Colour => {
    const v = tokens.get(token);
    if (v === undefined) throw new Error(`${theme}: no ${token}`);
    return parse(v);
  };
  const ground = raw("--bg").rgb;
  const solid = (token: string): Rgb => {
    const c = raw(token);
    const over = (i: 0 | 1 | 2): number => c.rgb[i] * c.alpha + ground[i] * (1 - c.alpha);
    return [over(0), over(1), over(2)];
  };
  return {
    ratio: (a, b) => {
      const [hi, lo] = [luminance(solid(a)), luminance(solid(b))].sort((x, y) => y - x);
      return (hi + 0.05) / (lo + 0.05);
    },
  };
}

const ROW = ".kb-hubsw__row";
const OPEN_ROW = '.kb-hubsw__row[aria-current="page"]';
const NEEDS_ROW = '.kb-hubsw__row[data-run="needs"]';

describe("hubSwitcher.css text contrast (WCAG 1.4.3, 4.5:1)", () => {
  it("the row's small secondary text takes its ink from --hubsw-quiet", () => {
    expect(decl(".kb-hubsw__meta", "color")).toBe("var(--hubsw-quiet)");
    expect(decl(".kb-hubsw__ctx-text", "color")).toBe("var(--hubsw-quiet)");
  });

  it.each(THEMES)("%s: secondary text on a plain row, hovered or not", (theme) => {
    const { ratio } = palette(theme);
    const ink = tokenOf(decl(ROW, "--hubsw-quiet"));
    expect(ratio(ink, tokenOf(decl(ROW, "background")))).toBeGreaterThanOrEqual(4.5);
    expect(ratio(ink, tokenOf(decl(`${ROW}:hover`, "background")))).toBeGreaterThanOrEqual(4.5);
  });

  it.each(THEMES)("%s: secondary text on the open terminal's tinted row", (theme) => {
    const { ratio } = palette(theme);
    expect(ratio(tokenOf(decl(OPEN_ROW, "--hubsw-quiet")), tokenOf(decl(OPEN_ROW, "background")))).toBeGreaterThanOrEqual(4.5);
  });

  it.each(THEMES)("%s: secondary text on a row that needs you", (theme) => {
    const { ratio } = palette(theme);
    const ink = tokenOf(decl(NEEDS_ROW, "--hubsw-quiet"));
    expect(ratio(ink, tokenOf(decl(ROW, "background")))).toBeGreaterThanOrEqual(4.5);
    expect(ratio(ink, tokenOf(decl(`${ROW}:hover`, "background")))).toBeGreaterThanOrEqual(4.5);
  });

  it.each(THEMES)("%s: a completed row's text on the ground it takes when hovered", (theme) => {
    const { ratio } = palette(theme);
    const ended = '.kb-hubsw__row[data-run="ended"]';
    expect(ratio(tokenOf(decl(ended, "color")), tokenOf(decl(`${ended}:hover`, "background")))).toBeGreaterThanOrEqual(4.5);
  });

  it.each(THEMES)("%s: the asks pill's word on a plain, a hovered and the open row", (theme) => {
    const { ratio } = palette(theme);
    const ink = tokenOf(decl(".kb-hubsw__row .kb-hubmark--asks", "color"));
    for (const ground of [decl(ROW, "background"), decl(`${ROW}:hover`, "background"), decl(OPEN_ROW, "background")]) {
      expect(ratio(ink, tokenOf(ground)), ground).toBeGreaterThanOrEqual(4.5);
    }
  });
});

describe("hubSwitcher.css focus ring on the open terminal (WCAG 2.4.7 / 1.4.11, 3:1)", () => {
  it.each(THEMES)("%s: the open row's ring is told from the row's own border and fill", (theme) => {
    const { ratio } = palette(theme);
    const ring = tokenOf(decl(`${OPEN_ROW}:focus-visible`, "outline-color"));
    expect(ring).not.toBe(tokenOf(decl(`${ROW}:focus-visible`, "outline")));
    expect(ratio(ring, tokenOf(decl(OPEN_ROW, "border-color")))).toBeGreaterThanOrEqual(3);
    expect(ratio(ring, tokenOf(decl(OPEN_ROW, "background")))).toBeGreaterThanOrEqual(3);
  });

  it.each(THEMES)("%s: the open mark's ring stands clear of the box and is told from its border and fill", (theme) => {
    const { ratio } = palette(theme);
    const open = '.kb-hubrail__mark[aria-current="page"]';
    const ring = tokenOf(decl(`${open}:focus-visible`, "outline-color"));
    expect(Number.parseFloat(decl(".kb-hubrail__mark:focus-visible", "outline-offset"))).toBeGreaterThanOrEqual(2);
    expect(ratio(ring, tokenOf(decl(open, "border-color")))).toBeGreaterThanOrEqual(3);
    expect(ratio(ring, tokenOf(decl(open, "background")))).toBeGreaterThanOrEqual(3);
    // The ring sits on the page ground, outside the box.
    expect(ratio(ring, "--bg")).toBeGreaterThanOrEqual(3);
  });
});
