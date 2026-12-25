// DK-READER - source-text checks for the reader stylesheet: every rule desktop-only and written `:root:root`,
// no raw colour and no raw font size, no tracked headings in the reader rail, and the dock-collapse rule that
// shrinks the grid column.
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};
const read = (rel: string): string => fs.readFileSync(new URL(rel, import.meta.url), "utf8");
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, "");

describe("desk/reader.css", () => {
  const css = strip(read("./reader.css"));

  it("has every rule inside one min-width: 861px block, each selector written :root:root", () => {
    const open = css.indexOf("@media (min-width: 861px) {");
    expect(open).toBeGreaterThanOrEqual(0);
    expect(css.slice(0, open).trim()).toBe("");
    const inner = css.slice(open + "@media (min-width: 861px) {".length, css.lastIndexOf("}"));
    const selectors = [...inner.matchAll(/(^|[{}])\s*([^{}@]+)\{/g)].map((m) => m[2].trim()).filter((s) => s !== "");
    expect(selectors.length).toBeGreaterThan(20);
    for (const sel of selectors) {
      for (const part of sel.split(",")) expect(part.trim(), sel).toMatch(/^:root:root(\s|$)/);
    }
  });

  it("has no raw hex colour and no raw pixel font size", () => {
    expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(css).not.toMatch(/font-size:\s*\d/);
  });

  it("sets no tracking on the rail headings and reads them at the small step, weight 600", () => {
    expect(css).not.toContain("0.16em");
    const h4 = css.match(/\.kb-pinsp h4\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(h4).toContain("font-size: var(--fs-sm)");
    expect(h4).toContain("font-weight: 600");
    expect(h4).toContain("letter-spacing: 0");
  });

  it("shrinks the dock column to the rail on every dock modifier when collapsed", () => {
    for (const m of ["inspector", "panel", "versions"]) {
      expect(css).toContain(`.detail--with-${m}:has(.kb-pinsp--rail)`);
    }
    expect(css).toMatch(/grid-template-columns:\s*1fr calc\(var\(--ctl-h\)/);
  });

  it("reserves a gutter beside the Topics index so it never paints over the artifact frame", () => {
    // 168px index + 14px right offset + a 12px gap: the gutter must not be smaller than the index it holds.
    const wide = css.match(/\.detail__main:has\(> \.kb-toc-spy\)\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(wide).toMatch(/padding-right:\s*194px/);
    expect(wide).toContain("box-sizing: border-box");
    // The rail's gutter stays when the index is opened over the page, so the page does not move.
    expect(css).toMatch(
      /\.detail__main:has\(> \.kb-toc-spy--shrunk\),\s*:root:root \.detail__main:has\(> \.kb-toc-spy--over\)\s*\{[^}]*padding-right:\s*38px/,
    );
  });

  it("takes the dock's width from the reader's choice, never over half the window", () => {
    expect(css).toMatch(/grid-template-columns:\s*minmax\(0, 1fr\) min\(var\(--kb-dock-w, 360px\), 50vw\)/);
  });
});
