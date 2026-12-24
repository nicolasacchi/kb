// The phone dock's buttons, measured in every registered theme: the label of the answer keys, the armed and the
// locked Ctrl, a quick reply and the solid accent keys, at rest and pressed. The ground and the ink of a state are
// what drive.css's own rules give it (the winning rule by specificity, then order), so a pressed rule that changes
// the ground and forgets the ink is caught too. A disabled control is not measured (WCAG 1.4.3 leaves it out).

import { describe, expect, it } from "vitest";
import { FLOOR_NONTEXT, FLOOR_TEXT, contrastRatio, deriveTheme, type DerivedTheme, type Rgb, type ThemeDef } from "@kb/ui/themes/derive";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");

const registry = JSON.parse(read("../../../../crates/kb-code-server/themes/registry.json")) as { themes: ThemeDef[] };
// The rules outside every at-rule: the media blocks of drive.css move and size things, they colour nothing here.
const css = read("./drive.css")
  .replace(/\/\*[\s\S]*?\*\//g, "")
  .replace(/@[^{;]+\{(?:[^{}]|\{(?:[^{}]|\{[^{}]*\})*\})*\}/g, "");

const SIMPLE = /\.[\w-]+|\[[^\]]+\]|:not\(:disabled\)|::?[\w-]+/g;

interface Rule {
  sel: string[][];
  weight: number;
  body: string;
}

const rules: Rule[] = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
  .flatMap((m) =>
    (m[1] ?? "").split(",").map((s) => {
      const sel = s
        .trim()
        .split(/[\s>]+/)
        .map((c) => c.match(SIMPLE) ?? []);
      return { sel, weight: sel.flat().length, body: m[2] ?? "" };
    }),
  )
  // A stable sort: equal weights keep the stylesheet's order, so the last match wins.
  .sort((a, b) => a.weight - b.weight);

/** What the cascade gives an element that carries exactly these simple selectors, under these ancestors. */
function won(prop: string, own: string[], above: string[]): string | null {
  const has = new Set([...own, ":not(:disabled)"]);
  const up = new Set([".kb-drive", ...above]);
  let value: string | null = null;
  for (const r of rules) {
    const last = r.sel[r.sel.length - 1] ?? [];
    if (last.length === 0 || !last.every((x) => has.has(x))) continue;
    if (!r.sel.slice(0, -1).every((c) => c.length > 0 && c.every((x) => up.has(x)))) continue;
    const m = new RegExp(`(?:^|[\\s;])${prop}:\\s*([^;]+);`).exec(r.body);
    if (m?.[1]) value = m[1].trim();
  }
  return value;
}

/** `color-mix(in srgb, a t, b)`, which is also `a` at alpha t painted over `b`. */
const mix = (a: Rgb, b: Rgb, t: number): Rgb => ({
  r: a.r * t + b.r * (1 - t),
  g: a.g * t + b.g * (1 - t),
  b: a.b * t + b.b * (1 - t),
});

/** A token as an opaque colour; a theme may author `--accent-bg` as a translucent wash, painted over `under`. */
function token(t: DerivedTheme, name: string, under: Rgb): Rgb {
  const c = t.colors[name];
  if (c) return c;
  const m = /^rgba\(\s*(\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\s*\)$/.exec(t.roles[name] ?? "");
  if (!m) throw new Error(`--${name} is not a colour the theme gives`);
  return mix({ r: Number(m[1]), g: Number(m[2]), b: Number(m[3]) }, under, Number(m[4]));
}

/** `var(--x)`, or `color-mix(in srgb, var(--x) N%, var(--y) | transparent)`, painted over `under`. */
function paint(t: DerivedTheme, value: string, under: Rgb): Rgb {
  const plain = /^var\(--([\w-]+)\)$/.exec(value);
  if (plain?.[1]) return token(t, plain[1], under);
  const m = /^color-mix\(in srgb, var\(--([\w-]+)\) (\d+)%, (?:var\(--([\w-]+)\)|transparent)\)$/.exec(value);
  if (!m?.[1]) throw new Error(`cannot read the colour ${value}`);
  return mix(token(t, m[1], under), m[3] ? token(t, m[3], under) : under, Number(m[2]) / 100);
}

const KEY = ".kb-drive__key";
const MOD = [KEY, ".kb-drive__key--mod"];
const BAR = [".kb-drive__keybar", ".kb-drive__keys"];

/** name, the element's own simple selectors, its ancestors', and the floor (a glyph alone is non-text). */
const BUTTONS: [name: string, own: string[], above: string[], floor: number][] = [
  ["answer key", [KEY, ".kb-drive__key--choice"], [".kb-drive__choice", ".kb-drive__keys"], FLOOR_TEXT],
  ["Ctrl, armed", [...MOD, '[data-mod="armed"]'], BAR, FLOOR_TEXT],
  ["Ctrl, locked", [...MOD, '[data-mod="locked"]'], BAR, FLOOR_TEXT],
  ["idle key", [KEY], BAR, FLOOR_TEXT],
  ["quick reply", [".kb-drive__reply"], [".kb-drive__replies"], FLOOR_TEXT],
  ["Enter, primary", [KEY, '[data-primary="1"]'], BAR, FLOOR_TEXT],
  ["Send", [".kb-drive__send"], [".kb-drive__composer-line"], FLOOR_TEXT],
  ["Type directly, on", [KEY, ".kb-drive__direct-toggle", '[aria-pressed="true"]', '[data-direct="on"]'], BAR, FLOOR_NONTEXT],
  ["Type directly, paused", [KEY, ".kb-drive__direct-toggle", '[aria-pressed="false"]', '[data-direct="paused"]'], BAR, FLOOR_NONTEXT],
];

describe("drive.css contrast, every theme", () => {
  it("reads the stylesheet: a pressed answer key and a pressed armed Ctrl take different rules", () => {
    expect(registry.themes.length).toBeGreaterThan(0);
    expect(won("background", [KEY, ".kb-drive__key--choice"], [])).toBe("var(--accent-bg)");
    expect(won("background", [KEY, ".kb-drive__key--choice", ":active"], [])).toBe("var(--bg-card-hi)");
    expect(won("background", [...MOD, '[data-mod="armed"]', ":active"], BAR)).toBe("var(--accent-bg)");
  });

  for (const def of registry.themes) {
    const t = deriveTheme(def);
    const dock = paint(t, won("background", [".kb-drive"], []) ?? "", { r: 0, g: 0, b: 0 });

    it(`${def.id}: every button's label reads on its own ground, at rest and pressed`, () => {
      for (const [name, own, above, floor] of BUTTONS) {
        for (const state of [[], [":active"]]) {
          const all = [...own, ...state];
          const ground = paint(t, won("background", all, above) ?? "", dock);
          const c = contrastRatio(paint(t, won("color", all, above) ?? "", ground), ground);
          expect(c, `${def.id}: ${name}${state.length > 0 ? ", pressed" : ""} = ${c.toFixed(2)}`).toBeGreaterThanOrEqual(floor);
        }
      }
    });

    it(`${def.id}: the words of the choice bar read on the dock`, () => {
      for (const cls of [".kb-drive__choice-caption", ".kb-drive__choice-options", ".kb-drive__choice-hint"]) {
        const c = contrastRatio(paint(t, won("color", [cls], [".kb-drive__choice"]) ?? "", dock), dock);
        expect(c, `${def.id}: ${cls} = ${c.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
      }
    });

    it(`${def.id}: the marks (armed underline, locked rule, focus ring) are at the non-text floor`, () => {
      const tone = (value: string | null): Rgb => paint(t, /var\(--accent[\w-]*\)$/.exec(value ?? "")?.[0] ?? "", dock);
      const armed = [...MOD, '[data-mod="armed"]'];
      const locked = [...MOD, '[data-mod="locked"]'];
      const marks: [string, Rgb, Rgb][] = [
        ["armed underline", tone(won("box-shadow", armed, BAR)), paint(t, won("background", armed, BAR) ?? "", dock)],
        ["locked rule", tone(won("border-color", locked, BAR)), dock],
        ["focus ring", tone(won("outline", [KEY, ":focus-visible"], BAR)), dock],
      ];
      for (const [name, mark, ground] of marks) {
        const c = contrastRatio(mark, ground);
        expect(c, `${def.id}: ${name} = ${c.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_NONTEXT);
      }
    });
  }
});
