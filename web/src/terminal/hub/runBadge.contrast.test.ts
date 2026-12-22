// TERMUI — the run-state pill's colours, measured in every registered theme on
// every surface the pill can sit on (the chrome surfaces, and `--accent-bg`,
// the open terminal's row): the word on its tint reads at the text floor, the
// mark (the pure tone) at the non-text floor. The percentages are read from
// runBadge.css, so the measurement is the stylesheet's own recipe.

import { describe, expect, it } from "vitest";
import { FLOOR_NONTEXT, FLOOR_TEXT, contrastRatio, deriveTheme, type Rgb, type ThemeDef } from "@kb/ui/themes/derive";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");

const css = read("./runBadge.css").replace(/\/\*[\s\S]*?\*\//g, "");
const registry = JSON.parse(read("../../../../crates/kb-code-server/themes/registry.json")) as { themes: ThemeDef[] };

/** The share (0..1) of the tone in the tinted rule's `prop: color-mix(in srgb, tone N%, other)`. */
function share(prop: string, other: string): number {
  const esc = other.replace(/[()]/g, "\\$&");
  const m = new RegExp(`[\\s;{]${prop}:\\s*color-mix\\(in srgb, var\\(--kb-runbadge-tone\\) (\\d+)%, ${esc}\\)`).exec(css);
  expect(m, `${prop} of the tinted pill`).not.toBeNull();
  return Number(m?.[1]) / 100;
}

/** `color-mix(in srgb, a t, b)`, which is also `a` at alpha t painted over `b`. */
const mix = (a: Rgb, b: Rgb, t: number): Rgb => ({
  r: a.r * t + b.r * (1 - t),
  g: a.g * t + b.g * (1 - t),
  b: a.b * t + b.b * (1 - t),
});

// `--ok` is the theme's green; needs and stalled share `--warn`.
const TONES = ["green", "warn"];
const SURFACES = ["bg", "bg-panel", "bg-panel-2", "bg-card", "bg-card-hi"];

/** Every ground a pill can sit on: the opaque surfaces, then the open row's `--accent-bg`.
 *  A theme may author that one as a translucent `rgba()`; it is then painted over each surface. */
function grounds(def: ThemeDef): [string, Rgb][] {
  const { colors, roles } = deriveTheme(def);
  const out: [string, Rgb][] = [];
  for (const s of SURFACES) {
    const c = colors[s];
    expect(c, `${def.id} --${s}`).toBeDefined();
    if (c) out.push([s, c]);
  }
  const opaque = colors["accent-bg"];
  if (opaque) return [...out, ["accent-bg", opaque]];
  const m = /^rgba\(\s*(\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\s*\)$/.exec(roles["accent-bg"] ?? "");
  expect(m, `${def.id} --accent-bg = ${roles["accent-bg"]}`).not.toBeNull();
  if (!m) return out;
  const wash: Rgb = { r: Number(m[1]), g: Number(m[2]), b: Number(m[3]) };
  return [...out, ...out.map(([s, c]): [string, Rgb] => [`accent-bg over ${s}`, mix(wash, c, Number(m[4]))])];
}

describe("RunBadge contrast, every theme", () => {
  const tint = share("background", "transparent");
  const word = share("color", "var(--ink)");

  it("the tinted states are working (ok) and needs/stalled (warn)", () => {
    expect(css).toMatch(/\[data-run="working"\]\s*\{\s*--kb-runbadge-tone:\s*var\(--ok\)/);
    expect(css).toMatch(/\[data-run="needs"\],\s*\.kb-runbadge\[data-run="stalled"\]\s*\{\s*--kb-runbadge-tone:\s*var\(--warn\)/);
    expect(registry.themes.length).toBeGreaterThan(0);
  });

  for (const def of registry.themes) {
    it(`${def.id}: word >= ${FLOOR_TEXT}:1 and mark >= ${FLOOR_NONTEXT}:1 on the tint`, () => {
      const { colors } = deriveTheme(def);
      const ink = colors.ink;
      expect(ink, `${def.id} --ink`).toBeDefined();
      const all = grounds(def);
      expect(all.map(([s]) => s).join(" ")).toContain("accent-bg");
      for (const [s, ground] of all) {
        for (const t of TONES) {
          const tone = colors[t];
          expect(tone, `${def.id} --${t}`).toBeDefined();
          if (!tone || !ink) continue;
          const pill = mix(tone, ground, tint);
          const w = contrastRatio(mix(tone, ink, word), pill);
          expect(w, `${def.id}: ${t} word on ${s} = ${w.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
          const m = contrastRatio(tone, pill);
          expect(m, `${def.id}: ${t} mark on ${s} = ${m.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_NONTEXT);
        }
      }
      // The quiet pill (idle, starting, ended): --ink-mute on --bg-card.
      const mute = colors["ink-mute"];
      const card = colors["bg-card"];
      expect(mute && card ? contrastRatio(mute, card) : 0, `${def.id}: quiet word`).toBeGreaterThanOrEqual(FLOOR_TEXT);
    });
  }
});
