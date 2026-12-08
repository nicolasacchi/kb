import { describe, expect, it } from "vitest";
import { FLOOR_NONTEXT, FLOOR_TEXT, contrastRatio, deriveTheme, type ThemeDef } from "./themes/derive";
import { KBC_THEMES } from "./themes/registry.gen";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};
const registry = JSON.parse(
  fs.readFileSync(new URL("../../crates/kb-code-server/themes/registry.json", import.meta.url), "utf8"),
) as { themes: ThemeDef[] };

// Notice tones (DK-U0a): the message is --ink on --bg-card; the leading icon and the stripe are --accent (info),
// --warn (warn) and --red (danger) on --bg-card. Text needs 4.5:1, the icon and stripe 3:1. The stripe and icon
// also sit on the page --bg when a notice is drawn straight on it, so that ground is held to the same floor.
const TONES = ["accent", "warn", "red"];
const GROUNDS = ["bg-card", "bg"];

describe("Notice contrast, every theme", () => {
  it("covers every registered theme", () => {
    expect(registry.themes.map((t) => t.id)).toEqual(KBC_THEMES.map((t) => t.id));
    expect(registry.themes.length).toBeGreaterThan(0);
  });

  for (const def of registry.themes) {
    it(`${def.id}: message text >= ${FLOOR_TEXT}:1, icon and stripe >= ${FLOOR_NONTEXT}:1`, () => {
      const { colors } = deriveTheme(def);
      for (const g of GROUNDS) {
        expect(colors[g], `${def.id} --${g}`).toBeDefined();
        expect(colors.ink, `${def.id} --ink`).toBeDefined();
        const text = contrastRatio(colors.ink, colors[g]);
        expect(text, `${def.id}: ink on ${g} = ${text.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
        for (const t of TONES) {
          expect(colors[t], `${def.id} --${t}`).toBeDefined();
          const r = contrastRatio(colors[t], colors[g]);
          expect(r, `${def.id}: ${t} on ${g} = ${r.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_NONTEXT);
        }
      }
    });
  }
});
