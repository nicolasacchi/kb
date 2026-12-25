// The rule for text colours: `--ink-dim`, the quietest one, is at least 4.5:1 on every ground text stands on (the
// surfaces, the diff tints, a selected row), `--ink-mute` and `--ink` stay visibly ahead of it, and a tag's own hue
// reads once `hueInk` has moved it. Measured in every registered theme (kb paints nothing else) and in kb-code's
// built-in palette, which lives in its own tokens.css.
import { describe, expect, it } from "vitest";
import { hueInk } from "../hueInk";
import {
  CODE_BG_ROLES,
  FLOOR_TEXT,
  HUE_INK_SOURCES,
  INK_FLOORS,
  SURFACE_BG_ROLES,
  clipOklch,
  contrastRatio,
  deriveTheme,
  hslToRgb,
  parseHex,
  toOklch,
  type DerivedTheme,
  type Rgb,
  type ThemeDef,
} from "./derive";

interface NodeFs {
  readFileSync(url: URL, enc: "utf8"): string;
  readdirSync(url: URL, opts: { recursive: true }): string[];
}
// web/'s tsconfig pulls ui/src in but has no Node types; this is the one Node call the file makes.
const node = globalThis as unknown as { process: { getBuiltinModule(id: "node:fs"): NodeFs } };
const fs = node.process.getBuiltinModule("node:fs");
const read = (rel: string): string => fs.readFileSync(new URL(rel, import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

const registry = JSON.parse(read("../../../crates/kb-code-server/themes/registry.json")) as { themes: ThemeDef[] };
const themes = registry.themes.map((def) => [def.id, def] as const);

/** Every ground text stands on, by name, from the emitted hex values. */
function groundsOf(t: DerivedTheme): [string, Rgb][] {
  return [...CODE_BG_ROLES.map((r): [string, Rgb] => [r, parseHex(t.roles[r])]), ...Object.entries(t.accentGrounds)];
}

describe("the three inks, every theme", () => {
  it("the floors keep an order: ink, mute, dim, and dim is AA text", () => {
    expect(INK_FLOORS.map((f) => f.role)).toEqual(["ink", "ink-mute", "ink-dim"]);
    const floors = INK_FLOORS.map((f) => f.floor);
    expect([...floors].sort((a, b) => b - a)).toEqual(floors);
    expect(floors[2]).toBeGreaterThanOrEqual(FLOOR_TEXT);
  });

  it.each(themes)("%s: each ink holds its floor on every ground, and the next louder one is ahead of it", (id, def) => {
    const t = deriveTheme(def);
    for (const [name, ground] of groundsOf(t)) {
      const ratios = INK_FLOORS.map(({ role, floor }) => {
        const r = contrastRatio(parseHex(t.roles[role]), ground);
        expect(r, `${id}: --${role} on ${name} = ${r.toFixed(2)}`).toBeGreaterThanOrEqual(floor);
        return r;
      });
      expect(ratios[0], `${id}: ink over mute on ${name}`).toBeGreaterThan(ratios[1]);
      expect(ratios[1], `${id}: mute over dim on ${name}`).toBeGreaterThan(ratios[2]);
    }
  });

  it.each(themes)("%s: the ink of a chosen chip reads on its ground", (id, def) => {
    const t = deriveTheme(def);
    const grounds = Object.entries(t.accentGrounds);
    expect(grounds.length, `${id}: --accent-bg can be measured`).toBeGreaterThan(0);
    for (const [name, ground] of grounds) {
      const r = contrastRatio(parseHex(t.roles["accent-soft"]), ground);
      expect(r, `${id}: --accent-soft on ${name} = ${r.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
    }
  });
});

describe("hueInk", () => {
  it("keeps the colour's own chroma and hue and clamps its lightness between the two theme tokens", () => {
    expect(hueInk("hsl(10, 64%, 64%)")).toBe(
      "oklch(from hsl(10, 64%, 64%) clamp(var(--hue-ink-min), l, var(--hue-ink-max)) c h)",
    );
  });

  it.each(themes)("%s: every tag and session hue reads as text", (id, def) => {
    const t = deriveTheme(def);
    const [min, max] = [Number(t.roles["hue-ink-min"]), Number(t.roles["hue-ink-max"])];
    const grounds = groundsOf(t);
    for (const { s, l } of HUE_INK_SOURCES) {
      for (let h = 0; h < 360; h += 15) {
        const own = toOklch(hslToRgb(h, s, l));
        const painted = clipOklch({ ...own, l: Math.max(min, Math.min(max, own.l)) });
        const worst = Math.min(...grounds.map(([, g]) => contrastRatio(painted, g)));
        expect(worst, `${id}: hsl(${h} ${s}% ${l}%)`).toBeGreaterThanOrEqual(FLOOR_TEXT);
      }
    }
  });
});

describe("kb-code's built-in palette (tokens.css)", () => {
  const css = read("../../../web-code/src/styles/tokens.css");
  /** The declarations of the rules with one of these selectors, later ones winning. */
  function scope(...selectors: string[]): Map<string, string> {
    const out = new Map<string, string>();
    // Only top-level rules: the media block repeats the light one for `system`.
    for (const m of css.matchAll(/(?:^|\n)([^\s@{}][^{}]*)\{([^{}]*)\}/g)) {
      if (!m[1].split(",").some((s) => selectors.includes(s.trim()))) continue;
      for (const d of m[2].matchAll(/(--[\w-]+):\s*([^;]+);/g)) out.set(d[1], d[2].trim());
    }
    return out;
  }
  function value(vars: Map<string, string>, name: string): string {
    const v = vars.get(name) ?? "";
    const alias = /^var\((--[\w-]+)\)$/.exec(v);
    return alias ? value(vars, alias[1]) : v;
  }
  const palettes = [
    ["kbc-dark", scope(":root", ':root[data-theme="dark"]')],
    ["kbc-light", scope(":root", ':root[data-theme="light"]')],
  ] as const;

  it.each(palettes)("%s: is the palette the registry derives, so it holds the same floors", (id, vars) => {
    const def = registry.themes.find((t) => t.id === id);
    if (!def) throw new Error(`no theme ${id}`);
    const { roles } = deriveTheme(def);
    const names = [
      ...SURFACE_BG_ROLES,
      "ink", "ink-mute", "ink-dim", "ink-faint", "hue-ink-min", "hue-ink-max",
      "accent", "accent-soft", "accent-bg", "accent-fg", "warn", "green", "red", "blue",
    ];
    expect(Object.fromEntries(names.map((n) => [n, value(vars, `--${n}`)]))).toEqual(
      Object.fromEntries(names.map((n) => [n, roles[n]])),
    );
  });

  it("`system` on a light desktop repoints the same roles as the explicit light theme", () => {
    const light = /\n:root\[data-theme="light"\]\s*\{([^{}]*)\}/.exec(css)?.[1] ?? "";
    const system = /:root\[data-theme="system"\]\s*\{([^{}]*)\}/.exec(css)?.[1] ?? "none";
    const lines = (block: string) => block.split(";").map((d) => d.trim()).filter(Boolean);
    expect(lines(system)).toEqual(lines(light));
  });
});

describe("the decorative ink", () => {
  // kb-code's own sheets are read by web-code/src/styles/ink.test.ts, in its own lane.
  it.each(["../", "../../../web/src/"])("paints no text in %s", (dir) => {
    const sheets = fs.readdirSync(new URL(dir, import.meta.url), { recursive: true }).filter((f) => f.endsWith(".css"));
    expect(sheets.length).toBeGreaterThan(10);
    for (const f of sheets) expect(read(`${dir}${f}`), f).not.toMatch(/(?:^|[\s;{])color:\s*var\(--ink-faint/);
  });
});
