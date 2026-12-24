// A board card's number and age, measured on the card in every registered theme. The colours are read
// from the stylesheet, so the measurement is of what the rules paint.

import { describe, expect, it } from "vitest";
import { FLOOR_TEXT, contrastRatio, deriveTheme, type ThemeDef } from "@kb/ui/themes/derive";

interface NodeFs {
  readFileSync(path: string, enc: "utf8"): string;
}
// The web tsconfig has no Node types; this is the one Node call the file makes.
const node = globalThis as unknown as { process: { getBuiltinModule(id: "node:fs"): NodeFs } };
const fs = node.process.getBuiltinModule("node:fs");
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");

const registry = JSON.parse(read("../../../crates/kb-code-server/themes/registry.json")) as { themes: ThemeDef[] };
const css = read("./slates.css").replace(/\/\*[\s\S]*?\*\//g, "");

/** The theme colour that `prop` names in the rule of exactly `selector`. */
function token(selector: string, prop: string): string {
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if ((m[1] ?? "").trim() !== selector) continue;
    const name = new RegExp(`(?:^|[\\s;])${prop}:\\s*var\\(--([a-z0-9-]+)\\)\\s*(?:;|$)`).exec(m[2] ?? "")?.[1];
    if (name) return name;
  }
  throw new Error(`no ${prop} token in "${selector}"`);
}

const ground = token(".slate-card", "background");
const inks = { number: token(".slate-card__seq", "color"), age: token(".slate-card__age", "color") };

describe("board card contrast, every theme (WCAG 1.4.3)", () => {
  it("the theme registry is read", () => {
    expect(registry.themes.length).toBeGreaterThan(0);
  });

  it.each(registry.themes.map((def) => [def.id, def] as const))("%s", (_id, def) => {
    const { colors } = deriveTheme(def);
    for (const [what, ink] of Object.entries(inks)) {
      const [fg, bg] = [colors[ink], colors[ground]];
      if (!fg || !bg) throw new Error(`${def.id}: --${ink} or --${ground} is no theme colour`);
      const r = contrastRatio(fg, bg);
      expect(r, `${def.id}: ${what} = ${r.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
    }
  });
});
