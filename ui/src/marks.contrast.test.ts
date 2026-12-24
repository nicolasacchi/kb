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

// StateMark / AttentionMark colour pairs. Marks (shapes) need 3:1, any text
// the row carries next to them (the "needs you" / "working" / "ended" words)
// needs 4.5:1. `green` is the theme colour behind `--ok` (the working mark).
const MARKS = ["warn", "green", "accent", "ink-mute"];
const GROUNDS = ["bg", "bg-panel", "bg-card"];

describe("StateMark and AttentionMark contrast, every theme", () => {
  it("covers every registered theme", () => {
    expect(registry.themes.map((t) => t.id)).toEqual(KBC_THEMES.map((t) => t.id));
    expect(registry.themes.length).toBeGreaterThan(0);
  });

  for (const def of registry.themes) {
    it(`${def.id}: marks >= ${FLOOR_NONTEXT}:1, words >= ${FLOOR_TEXT}:1`, () => {
      const { colors } = deriveTheme(def);
      for (const g of GROUNDS) {
        expect(colors[g], `${def.id} --${g}`).toBeDefined();
        for (const m of MARKS) {
          expect(colors[m], `${def.id} --${m}`).toBeDefined();
          const r = contrastRatio(colors[m], colors[g]);
          expect(r, `${def.id}: ${m} mark on ${g} = ${r.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_NONTEXT);
        }
        // Row words: "needs you" in warn, "working" in green, "ended" in ink-mute.
        for (const m of ["warn", "green", "ink-mute"]) {
          const r = contrastRatio(colors[m], colors[g]);
          expect(r, `${def.id}: ${m} text on ${g} = ${r.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
        }
      }
    });
  }
});
