// The solid accent grounds and their inks, measured in every registered theme on
// the hex values the generated CSS carries: `--accent-fill` (kb's primary buttons
// and chosen options) and `--accent` under `--accent-fg` (the code app's).
//
// The second half pins HOW a theme gets there: white on the plain mix wherever that
// reads, else the best ink the theme has, and the fill's lightness moves last and
// only up to the floor.
import { describe, expect, it } from "vitest";
import { FLOOR_TEXT, contrastRatio, deriveTheme, parseHex, toHex, toOklch, type Rgb, type ThemeDef } from "./derive";

interface NodeFs {
  readFileSync(url: URL, enc: "utf8"): string;
}
// web/'s tsconfig pulls ui/src in but has no Node types; this is the one Node call the file makes.
const node = globalThis as unknown as { process: { getBuiltinModule(id: "node:fs"): NodeFs } };
const fs = node.process.getBuiltinModule("node:fs");

const registry = JSON.parse(
  fs.readFileSync(new URL("../../../crates/kb-code-server/themes/registry.json", import.meta.url), "utf8"),
) as { themes: ThemeDef[] };

const WHITE: Rgb = { r: 255, g: 255, b: 255 };
/// One lightness step of the repair pass moves the ratio by less than this.
const ONE_STEP = 0.1;

const cases = registry.themes.map((def) => [def.id, def] as const);

describe("the solid accent fill, every theme", () => {
  it("reads the registry", () => {
    expect(cases.length).toBeGreaterThan(0);
  });

  it.each(cases)("%s: the ink reads on its ground", (id, def) => {
    const { roles } = deriveTheme(def);
    for (const [ground, ink] of [
      ["accent-fill", "accent-fill-fg"],
      ["accent", "accent-fg"],
    ] as const) {
      const r = contrastRatio(parseHex(roles[ink]), parseHex(roles[ground]));
      expect(r, `${id}: --${ink} on --${ground} = ${r.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
    }
  });

  it.each(cases)("%s: moves no further from white on the plain mix than it must", (id, def) => {
    const { roles } = deriveTheme(def);
    const accent = parseHex(roles["accent"]);
    const share = def.appearance === "dark" ? 0.72 : 0.88;
    const plain: Rgb = { r: accent.r * share, g: accent.g * share, b: accent.b * share };
    const fill = parseHex(roles["accent-fill"]);
    const ink = parseHex(roles["accent-fill-fg"]);

    if (contrastRatio(plain, WHITE) >= FLOOR_TEXT) {
      expect([toHex(fill), toHex(ink)]).toEqual([toHex(plain), "#ffffff"]);
      return;
    }
    const inks = [WHITE, parseHex(roles["bg"]), parseHex(roles["ink"])];
    const best = Math.max(...inks.map((c) => contrastRatio(plain, c)));
    expect(contrastRatio(plain, ink), `${id}: the better ink`).toBeCloseTo(best, 2);
    // Measured as it is painted: a mix just over the floor can round to just under it.
    if (contrastRatio(parseHex(toHex(plain)), ink) >= FLOOR_TEXT) {
      expect(toHex(fill), `${id}: the ink alone was enough`).toBe(toHex(plain));
      return;
    }
    expect(contrastRatio(fill, ink), `${id}: stops at the floor`).toBeLessThan(FLOOR_TEXT + ONE_STEP);
    const turn = Math.abs(toOklch(fill).h - toOklch(plain).h);
    expect(Math.min(turn, 360 - turn), `${id}: keeps the hue`).toBeLessThan(2);
  });
});
