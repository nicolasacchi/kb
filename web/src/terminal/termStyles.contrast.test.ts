// Every terminal style, on the ground it is really drawn on: its own colours, and the ones the programs
// in a terminal bring along. The second kind is why this exists. No palette of ours changes a colour a
// program states itself, so a style is only offered when those can be read on its ground.

import { describe, expect, it } from "vitest";
import { contrastRatio, oklabDistance, parseHex, type Rgb } from "@kb/ui/themes/derive";
import harness from "./harnessColours.fixture.json";
import { TERMINAL_STYLES, styleThemeId, xtermTheme, type TerminalKind } from "./termStyles";

const KINDS: readonly TerminalKind[] = ["light", "dark"];
const HUES = ["red", "green", "yellow", "blue", "magenta", "cyan"] as const;
const BRIGHT = ["brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightMagenta", "brightCyan", "brightWhite"] as const;
/** omp's own themes for each kind of ground. Titanium is what it wears on a dark one when nothing is set. */
const OMP = { light: [harness.omp.light], dark: [harness.omp.titanium, harness.omp.dark] };
/** The engine's `minimumContrastRatio` in a terminal without pictures. */
const FLOOR = 4.5;

/** A palette colour over the ground: a theme may state its selection as `rgba()`, and xterm blends it. */
function over(colour: string | undefined, ground: Rgb): Rgb {
  if (!colour) throw new Error("the style has no such colour");
  const m = /^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/.exec(colour);
  if (!m) return parseHex(colour);
  const a = Number(m[4]);
  const mix = (c: string, g: number): number => Math.round(Number(c) * a + g * (1 - a));
  return { r: mix(m[1], ground.r), g: mix(m[2], ground.g), b: mix(m[3], ground.b) };
}

/** xterm's own repair: the text goes a tenth of the way to black, or to white, until it can be read. */
function floored(text: Rgb, ground: Rgb): Rgb {
  const walk = (step: (c: number) => number): Rgb => {
    let c = text;
    while (contrastRatio(c, ground) < FLOOR) {
      const next = { r: step(c.r), g: step(c.g), b: step(c.b) };
      if (next.r === c.r && next.g === c.g && next.b === c.b) break;
      c = next;
    }
    return c;
  };
  const down = walk((c) => c - Math.ceil(c * 0.1));
  const up = walk((c) => c + Math.ceil((255 - c) * 0.1));
  return contrastRatio(down, ground) >= contrastRatio(up, ground) ? down : up;
}

const weak = (colours: Record<string, string>, ground: Rgb): string[] =>
  Object.entries(colours)
    .filter(([, c]) => contrastRatio(parseHex(c), ground) < FLOOR)
    .map(([role, c]) => `${role} ${c}`);

const STYLES = TERMINAL_STYLES.flatMap((style) =>
  KINDS.map((kind) => {
    const id = styleThemeId(style, kind);
    if (id === null) throw new Error(`${style} has no ${kind} half`);
    const theme = xtermTheme(id);
    return { id, kind, theme, ground: over(theme.background, { r: 0, g: 0, b: 0 }) };
  }),
);
const styleOf = (id: string): (typeof STYLES)[number] => {
  const s = STYLES.find((x) => x.id === id);
  if (!s) throw new Error(`no style ${id}`);
  return s;
};

describe("a terminal style on its own ground", () => {
  it("there are seven, each with a light and a dark half", () => {
    expect(new Set(STYLES.map((s) => s.id)).size).toBe(14);
  });

  it.each(STYLES)("$id: text, colours, cursor and selection can be read", ({ theme, ground, id }) => {
    const ink = over(theme.foreground, ground);
    expect(contrastRatio(ink, ground), `${id} text`).toBeGreaterThanOrEqual(6);
    for (const k of [...HUES, "white" as const, ...BRIGHT]) {
      expect(contrastRatio(over(theme[k], ground), ground), `${id} ${k} ${theme[k]}`).toBeGreaterThanOrEqual(FLOOR);
    }
    expect(contrastRatio(over(theme.cursor, ground), ground), `${id} cursor`).toBeGreaterThanOrEqual(FLOOR);
    const selected = over(theme.selectionForeground, ground);
    for (const k of ["selectionBackground", "selectionInactiveBackground"] as const) {
      expect(contrastRatio(selected, over(theme[k], ground)), `${id} text on ${k}`).toBeGreaterThanOrEqual(FLOOR);
    }
  });

  it.each(STYLES)("$id: the six hues are six", ({ theme, ground, id }) => {
    HUES.forEach((a, i) => {
      for (const b of HUES.slice(i + 1)) {
        expect(oklabDistance(over(theme[a], ground), over(theme[b], ground)), `${id} ${a} and ${b}`).toBeGreaterThanOrEqual(0.05);
      }
    });
  });

  it("a selection is seen on Modus's black", () => {
    const { theme, ground } = styleOf("modus-vivendi");
    expect(contrastRatio(over(theme.selectionBackground, ground), ground)).toBeGreaterThanOrEqual(2);
  });
});

describe(`omp ${harness.omp.version} and Claude ${harness.claude.version} on every style of their kind`, () => {
  it.each(STYLES)("$id: each of omp's text colours can be read without help", ({ kind, ground }) => {
    for (const colours of OMP[kind]) {
      expect(Object.keys(colours)).toHaveLength(49);
      expect(weak(colours, ground)).toEqual([]);
    }
  });

  it.each(STYLES)("$id: Claude's text can be read after the contrast floor", ({ kind, theme, ground, id }) => {
    for (const [role, c] of Object.entries(harness.claude.text)) {
      expect(contrastRatio(floored(parseHex(c), ground), ground), `${id} ${role}`).toBeGreaterThanOrEqual(FLOOR);
    }
    if (kind !== "light") return;
    for (const [role, c] of Object.entries(harness.claude.lightGrounds)) {
      const block = parseHex(c);
      const text = floored(over(theme.foreground, ground), block);
      expect(contrastRatio(text, block), `${id} text on ${role}`).toBeGreaterThanOrEqual(FLOOR);
    }
  });

  // The check can see the problem it is there for.
  it("a program that paints for a dark ground fails on a light style", () => {
    expect(weak(harness.omp.titanium, styleOf("github-light").ground)).toHaveLength(49);
  });
});
