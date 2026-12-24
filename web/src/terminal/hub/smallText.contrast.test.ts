// TERMUI - three small texts measured in every registered theme: the confirm dialog's danger
// button ("End terminal"), "(experimental)" in the launch dialog and the count on the top bar's
// doors. Each colour is read from its stylesheet, so the measurement is the rule's own recipe.

import { describe, expect, it } from "vitest";
import { FLOOR_TEXT, contrastRatio, deriveTheme, type Rgb, type ThemeDef } from "@kb/ui/themes/derive";

interface NodeFs {
  readFileSync(path: string, enc: "utf8"): string;
}
// The web tsconfig has no Node types; this is the one Node call the file makes.
const node = globalThis as unknown as { process: { getBuiltinModule(id: "node:fs"): NodeFs } };
const fs = node.process.getBuiltinModule("node:fs");
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");
const sheet = (rel: string): string => read(rel).replace(/\/\*[\s\S]*?\*\//g, "");

const registry = JSON.parse(read("../../../../crates/kb-code-server/themes/registry.json")) as { themes: ThemeDef[] };

/** The declarations of the first rule whose selector is exactly `selector`. */
function rule(css: string, selector: string): Map<string, string> {
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if ((m[1] ?? "").trim() !== selector) continue;
    const out = new Map<string, string>();
    for (const d of (m[2] ?? "").split(";")) {
      const colon = d.indexOf(":");
      if (colon !== -1) out.set(d.slice(0, colon).trim(), d.slice(colon + 1).trim());
    }
    return out;
  }
  throw new Error(`no rule for "${selector}"`);
}

function decl(of: Map<string, string>, prop: string): string {
  const v = of.get(prop);
  if (v === undefined) throw new Error(`no "${prop}"`);
  return v;
}

/** `a` at alpha `t` over `b`, which is also `color-mix(in srgb, a t, b)`. */
const mix = (a: Rgb, b: Rgb, t: number): Rgb => ({
  r: a.r * t + b.r * (1 - t),
  g: a.g * t + b.g * (1 - t),
  b: a.b * t + b.b * (1 - t),
});

/** tokens.css names the theme's red `--err`. */
const ALIAS: Readonly<Record<string, string>> = { err: "red" };

/** A `var(--x)` or a `color-mix(in srgb, var(--x) N%, var(--y) | transparent)`, painted over `ground`. */
function paint(def: ThemeDef, value: string, ground?: Rgb): Rgb {
  const { colors } = deriveTheme(def);
  const token = (v: string): Rgb => {
    const name = /^var\(--([a-z0-9-]+)\)$/.exec(v)?.[1] ?? "";
    const c = colors[ALIAS[name] ?? name];
    if (!c) throw new Error(`${def.id}: not a theme colour: "${v}"`);
    return c;
  };
  const m = /^color-mix\(in srgb, (var\(--[a-z0-9-]+\)) (\d+)%, (.+)\)$/.exec(value);
  if (!m) return token(value);
  const other = m[3] ?? "";
  if (other === "transparent" && !ground) throw new Error(`"${value}" needs a ground`);
  return mix(token(m[1] ?? ""), other === "transparent" ? (ground as Rgb) : token(other), Number(m[2]) / 100);
}

const danger = rule(sheet("../../styles/app.css"), ".confirm__go.is-danger");
const launch = sheet("./LaunchDialog.css");
const chip = rule(launch, ".kb-launch__chip");
const experimental = rule(launch, ".kb-launch__exp");
const badge = rule(sheet("../../../../ui/src/doorstrip.css"), ".kb-door__badge");
const bar = rule(sheet("../../../../ui/src/spine.css"), ".kb-spine");

describe("small text contrast, every theme (WCAG 1.4.3)", () => {
  it("the theme registry is read", () => {
    expect(registry.themes.length).toBeGreaterThan(0);
  });

  it("(experimental) is never fainter than the chip's own label, chosen or not", () => {
    expect(experimental.has("opacity")).toBe(false);
    expect(experimental.has("color")).toBe(false);
  });

  it.each(registry.themes.map((def) => [def.id, def] as const))("%s", (_id, def) => {
    const ratios = {
      "danger button": contrastRatio(paint(def, decl(danger, "color")), paint(def, decl(danger, "background"))),
      "(experimental)": contrastRatio(paint(def, decl(chip, "color")), paint(def, decl(chip, "background"))),
      "door count": contrastRatio(
        paint(def, decl(badge, "color")),
        paint(def, decl(badge, "background"), paint(def, decl(bar, "background"))),
      ),
    };
    for (const [what, r] of Object.entries(ratios)) {
      expect(r, `${def.id}: ${what} = ${r.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
    }
  });
});
