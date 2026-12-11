// PH2LONG: source pins for the phone Settings sheet and the DaemonsManager confirm.
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};
const read = (rel: string): string =>
  fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");

describe("PH2LONG source pins", () => {
  const css = read("./long.css").replace(/\/\*[\s\S]*?\*\//g, "");

  it("long.css scrolls .dash__table in place and every selector starts :root:root", () => {
    expect(css).toMatch(/:root:root \.dash__table \{[^}]*overflow-x: auto/);
    const selectors = [...css.matchAll(/^\s*([^{}\n/*][^{}]*?)\s*[{,]\s*$/gm)]
      .map((m) => m[1].trim())
      .filter((s) => s.startsWith(":root:root") || s.startsWith(".") || s.startsWith("#"));
    expect(selectors.length).toBeGreaterThan(5);
    for (const s of selectors) expect(s.startsWith(":root:root")).toBe(true);
  });

  it("long.css lifts the save bar by the tab bar token, never a literal", () => {
    expect(css).toMatch(/:root:root \.cfg__bar \{\s*bottom: calc\(var\(--tabbar-h\) \+ env\(safe-area-inset-bottom\)\)/);
  });

  it("DaemonsManager removes through useConfirm", () => {
    const src = read("../../components/DaemonsManager.tsx");
    expect(src).toContain("useConfirm");
    expect(src).toContain('confirmLabel: "Remove"');
  });
});
