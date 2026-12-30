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

// The right rail's mini strip draws its state block (the vertical "working" / "needs you" /
// "stalled" word) as this same pill: the element carries `.kb-runbadge` (MiniRail.dom.test.tsx),
// so everything measured above holds for it as long as its own stylesheet adds no colour and the
// strip's ground is one of the measured surfaces.
describe("the mini rail's state block is the same pill", () => {
  const mini = read("../rail/mini/miniRail.css").replace(/\/\*[\s\S]*?\*\//g, "");
  const rules = [...mini.matchAll(/([^{}]+)\{([^}]*)\}/g)].map((m) => ({ sel: (m[1] ?? "").trim(), body: m[2] ?? "" }));

  it("the strip's ground is a surface the pill is measured on", () => {
    // The strip is the shared side panel's box, and nothing of its own changes that ground.
    const panel = read("../../../../ui/src/sidepanel.css");
    const ground = /:where\(\.kb-panel\) \{[^}]*[\s;]background:\s*var\(--([a-z0-9-]+)\)\s*;/.exec(panel)?.[1];
    expect(/\.kb-panel__mini \{([^}]*)\}/.exec(panel)?.[1]).not.toMatch(/background/);
    expect(mini).not.toContain(".kb-termshell__mini {");
    expect(ground, "the mini strip's background token").toBeDefined();
    expect(SURFACES).toContain(ground);
  });

  it("its stylesheet sets no colour and no background on the state block, its word or its time", () => {
    const own = rules.filter((r) => /kb-minirail__(?:state|mark|word|age)/.test(r.sel));
    expect(own.map((r) => r.sel).join(" | ")).toContain(".kb-minirail__word");
    for (const r of own) {
      expect(r.body, r.sel).not.toMatch(/(?:^|[\s;])(?:color|background(?:-color)?)\s*:/);
    }
  });
});

// The side panel's tab count badge (one rule for the open strip and the closed one) is small digits in the
// warn tone, or in the working tone for a count of what runs (`data-tone="ok"`). They cover the button's corner,
// so their tint is mixed into an opaque surface instead of transparent; otherwise they are the pill's recipe.
// The stylesheet's own numbers are read,
// held to the pill's and measured.
describe("rail tab count badges use the pill's recipe", () => {
  const BADGES: [file: string, sel: string][] = [
    ["../../../../ui/src/sidepanel.css", ".kb-panel__badge"],
  ];
  const pill = {
    word: share("color", "var(--ink)"),
    tint: share("background", "transparent"),
    border: share("border-color", "transparent"),
  };

  for (const [file, sel] of BADGES) {
    const sheet = read(file).replace(/\/\*[\s\S]*?\*\//g, "");
    const body = new RegExp(`(?:^|\\})\\s*${sel.replace(/\./g, "\\.")}\\s*\\{([^}]*)\\}`, "m").exec(sheet)?.[1] ?? "";
    const word = /(?:^|[\s;])color:\s*color-mix\(in srgb, var\(--panel-count-tone\) (\d+)%, var\(--ink\)\)\s*;/.exec(body);
    const tint = /(?:^|[\s;])background:\s*color-mix\(in srgb, var\(--panel-count-tone\) (\d+)%, var\(--([a-z0-9-]+)\)\)\s*;/.exec(body);
    const border = /(?:^|[\s;])border:\s*1px solid color-mix\(in srgb, var\(--panel-count-tone\) (\d+)%, transparent\)\s*;/.exec(body);

    it(`${sel}: the digit, tint and border shares are the pill's, on a measured surface`, () => {
      expect(word, "color").not.toBeNull();
      expect(tint, "background").not.toBeNull();
      expect(border, "border").not.toBeNull();
      expect(Number(word?.[1]) / 100).toBe(pill.word);
      expect(Number(tint?.[1]) / 100).toBe(pill.tint);
      expect(Number(border?.[1]) / 100).toBe(pill.border);
      expect(SURFACES).toContain(tint?.[2]);
      expect(body).toMatch(/--panel-count-tone:\s*var\(--warn\);/);
      expect(sheet).toContain(`${sel}[data-tone="ok"] {\n  --panel-count-tone: var(--ok);`);
    });

    for (const def of registry.themes) {
      it(`${sel}, ${def.id}: digit >= ${FLOOR_TEXT}:1 on its tint`, () => {
        const { colors } = deriveTheme(def);
        for (const t of TONES) {
          const tone = colors[t];
          const ink = colors.ink;
          const surface = colors[tint?.[2] ?? ""];
          expect(tone && ink && surface, `${def.id} --${t}, --ink, --${tint?.[2]}`).toBeTruthy();
          if (!tone || !ink || !surface) return;
          const ground = mix(tone, surface, Number(tint?.[1]) / 100);
          const d = contrastRatio(mix(tone, ink, Number(word?.[1]) / 100), ground);
          expect(d, `${def.id}: ${t} digit on tinted ${tint?.[2]} = ${d.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
        }
      });
    }
  }
});
