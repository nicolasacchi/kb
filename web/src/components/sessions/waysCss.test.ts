// The stylesheet of what belongs together: tokens only, a finger's size for every press on a phone, readable in every
// theme on both grounds it stands on, and no colour of its own for a way.
import { describe, expect, it } from "vitest";
import { FLOOR_TEXT, contrastRatio, deriveTheme, type ThemeDef } from "@kb/ui/themes/derive";

interface NodeFs {
  readFileSync(path: string, enc: "utf8"): string;
}
// The web tsconfig has no Node types; this is the one Node call the file makes.
const fs = (globalThis as unknown as { process: { getBuiltinModule(id: "node:fs"): NodeFs } }).process.getBuiltinModule("node:fs");
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");
const css = read("./ways.css").replace(/\/\*[\s\S]*?\*\//g, "");
const { themes } = JSON.parse(read("../../../../crates/kb-code-server/themes/registry.json")) as { themes: ThemeDef[] };

describe("ways.css", () => {
  it("has no literal colour, size or stacking, and only the quiet and the normal ink", () => {
    expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b|z-index|font-size:\s*[0-9]/);
    expect(new Set([...css.matchAll(/[\s;{]color:\s*([^;]+);/g)].map((m) => m[1]))).toEqual(new Set(["var(--ink-mute)", "var(--ink)", "inherit"]));
  });

  it("every press is a finger wide and high on a phone", () => {
    const phone = css.slice(css.indexOf("@media (pointer: coarse), (max-width: 860px)"));
    expect(phone).toMatch(/\.kb-ways__open \{[^}]*min-width: var\(--touch-min\);[^}]*min-height: var\(--touch-min\);/);
    expect(phone).toMatch(/\.kb-ways__btn,\s*\.kb-ways__more > summary \{[^}]*min-height: var\(--touch-min\);/);
    const conv = read("../../terminal/convview/convphone.css");
    expect(conv).toMatch(/\.kb-convview\[data-phone\] \.kb-convview__leftbtn \{[^}]*min-width: var\(--touch-min\);[^}]*min-height: var\(--touch-min\);/);
    expect(read("../../styles/worklog.css")).toMatch(/\.kb-wlog__row--family \{[^}]*min-height: var\(--touch-min\);/);
  });

  it("the second line has the whole width of its row", () => {
    expect(css).toMatch(/\.kb-ways__line \{[^}]*grid-column: 1 \/ -1;/);
    expect(read("../../terminal/many/many.css")).toMatch(/\.kb-hub__item:has\(> :is\([^)]*\.kb-ways__line\)\) \{\s*display: grid;/);
  });

  it.each(themes.map((d) => [d.id, d] as const))("the second line is readable in %s", (_id, def) => {
    expect(css).toMatch(/\.kb-ways__line \{[^}]*color: var\(--ink-mute\);/);
    const { colors } = deriveTheme(def);
    for (const ground of ["bg", "bg-card"]) {
      const [fg, bg] = [colors["ink-mute"], colors[ground]];
      if (!fg || !bg) throw new Error(`${def.id}: no --ink-mute or --${ground}`);
      expect(contrastRatio(fg, bg), `${def.id} on ${ground}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
    }
  });
});
