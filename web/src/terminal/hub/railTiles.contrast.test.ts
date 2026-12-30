// LISTMARKS - the mini rail's tiles, measured in every registered theme: the letters on the tint of every project
// hue, an ended tile's and the open one's letters, and the state mark on its own ground. The colours and the share
// are read from hubSwitcher.css, so the measurement is the stylesheet's own recipe.
import { describe, expect, it } from "vitest";
import { FLOOR_NONTEXT, FLOOR_TEXT, PROV_HUES, contrastRatio, deriveTheme, type Rgb, type ThemeDef } from "@kb/ui/themes/derive";

interface NodeFs {
  readFileSync(path: string, enc: "utf8"): string;
}
// The web tsconfig has no Node types; this is the one Node call the file makes.
const node = globalThis as unknown as { process: { getBuiltinModule(id: "node:fs"): NodeFs } };
const fs = node.process.getBuiltinModule("node:fs");
const read = (rel: string): string =>
  fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

const css = read("../../styles/hubSwitcher.css");
const registry = JSON.parse(read("../../../../crates/kb-code-server/themes/registry.json")) as { themes: ThemeDef[] };

/** The value of `prop` in the first rule whose whole selector is `selector`. */
function decl(selector: string, prop: string): string {
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if ((m[1] ?? "").trim() !== selector) continue;
    for (const d of (m[2] ?? "").split(";")) {
      const at = d.indexOf(":");
      if (at !== -1 && d.slice(0, at).trim() === prop) return d.slice(at + 1).trim();
    }
  }
  throw new Error(`hubSwitcher.css: no "${prop}" in "${selector}"`);
}
const px = (selector: string, prop: string): number => Number.parseFloat(decl(selector, prop));

const mix = (a: Rgb, b: Rgb, t: number): Rgb => ({
  r: a.r * t + b.r * (1 - t),
  g: a.g * t + b.g * (1 - t),
  b: a.b * t + b.b * (1 - t),
});

const TILE = ".kb-hubrail__mark";
const ENDED = `${TILE}[data-run="ended"]`;
const OPEN = `${TILE}[aria-current="page"]`;

describe("rail tiles: colours", () => {
  const share = Number(/^color-mix\(in srgb, var\(--hubrail-hue\) (\d+)%, var\(--bg\)\)$/.exec(decl(TILE, "background"))?.[1]) / 100;

  it("the letters are ink on the tint, muted ink on an ended tile, ink or muted ink on the open one; the state stands on the ground", () => {
    expect(share).toBeGreaterThan(0);
    expect(decl(TILE, "color")).toBe("var(--ink)");
    expect(decl(ENDED, "color")).toBe("var(--ink-mute)");
    expect(decl(ENDED, "background")).toBe("transparent");
    expect(decl(OPEN, "background")).toBe("var(--accent-bg)");
    expect(decl(".kb-hubrail__state", "background")).toBe("var(--bg)");
    expect(registry.themes.length).toBeGreaterThan(0);
  });

  it.each(registry.themes.map((def) => [def.id, def] as const))("%s: letters >= 4.5:1, state marks >= 3:1", (id, def) => {
    const { colors, accentGrounds } = deriveTheme(def);
    const need = (role: string): Rgb => {
      const c = colors[role];
      if (!c) throw new Error(`${id}: no --${role}`);
      return c;
    };
    const bg = need("bg");
    for (let i = 0; i < PROV_HUES; i += 1) {
      const r = contrastRatio(need("ink"), mix(need(`prov-hue-${i}`), bg, share));
      expect(r, `${id}: letters on hue ${i} = ${r.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
    }
    expect(contrastRatio(need("ink-mute"), bg), `${id}: ended letters`).toBeGreaterThanOrEqual(FLOOR_TEXT);
    for (const [name, ground] of Object.entries(accentGrounds)) {
      for (const ink of ["ink", "ink-mute"]) {
        expect(contrastRatio(need(ink), ground), `${id}: --${ink} on ${name}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
      }
    }
    for (const mark of ["warn", "green", "ink-mute"]) {
      expect(contrastRatio(need(mark), bg), `${id}: --${mark} mark`).toBeGreaterThanOrEqual(FLOOR_NONTEXT);
    }
  });
});

describe("rail tiles: sizes", () => {
  it("the tile fits the 44 px column with room for its focus ring", () => {
    const ring = 2 + px(`${TILE}:focus-visible,\n.kb-hubrail__ended:focus-visible,\n.kb-hubrail__link:focus-visible`, "outline-offset");
    expect(px(TILE, "width") + 2 * ring).toBeLessThanOrEqual(px(".kb-hubrail", "width"));
    expect(px(TILE, "width")).toBe(px(".kb-hubrail__ended", "width"));
  });

  it("the letters are never under 12 px, and end above the state mark", () => {
    expect(decl(".kb-hubrail__letters", "font-size")).toBe("var(--fs-md)");
    const sizes = [...read("../../../../ui/src/tokens.css").matchAll(/--fs-md:\s*(\d+)px/g)].map((m) => Number(m[1]));
    expect(sizes.length).toBeGreaterThan(0);
    expect(Math.min(...sizes)).toBeGreaterThanOrEqual(12);
    // Inside the 1 px border: the letters' line box, then the 12 px mark with its padding.
    const inner = px(TILE, "height") - 2;
    const mark = 12 + 2 * px(".kb-hubrail__state", "padding");
    expect(px(TILE, "padding-top") + Math.max(...sizes)).toBeLessThanOrEqual(inner - mark);
  });

  it("the attention dot is at the top, the state at the bottom", () => {
    expect(px(".kb-hubrail__dot", "top") + px(".kb-hubrail__dot", "height")).toBeLessThanOrEqual(px(TILE, "padding-top") + 1);
    expect(px(".kb-hubrail__state", "bottom")).toBe(0);
  });
});
