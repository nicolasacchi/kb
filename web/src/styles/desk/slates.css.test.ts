// DK-SESS-B - source-text checks for the slates stylesheets: the desktop rules' shape and the type and token
// hygiene of the base file (no sub-12px type outside the phone blocks, no hex fallbacks in var()).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};
const read = (rel: string): string => fs.readFileSync(new URL(rel, import.meta.url), "utf8");
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, "");

function blocks(css: string, want: RegExp): string[] {
  const out: string[] = [];
  const re = /@media[^{]*\{/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(css))) {
    let depth = 1;
    let i = re.lastIndex;
    while (i < css.length && depth > 0) {
      if (css[i] === "{") depth++;
      else if (css[i] === "}") depth--;
      i++;
    }
    if (want.test(m[0])) out.push(css.slice(m.index, i));
    re.lastIndex = i;
  }
  return out;
}

describe("desk/slates.css", () => {
  const css = strip(read("./slates.css"));

  it("has every rule inside one min-width: 861px block, each selector written :root:root", () => {
    const open = css.indexOf("@media (min-width: 861px) {");
    expect(open).toBeGreaterThanOrEqual(0);
    expect(css.slice(0, open).trim()).toBe("");
    const inner = css.slice(open + "@media (min-width: 861px) {".length, css.lastIndexOf("}"));
    const selectors = [...inner.matchAll(/(^|[{}])\s*([^{}@]+)\{/g)].map((m) => m[2].trim()).filter((s) => s !== "");
    expect(selectors.length).toBeGreaterThan(8);
    for (const group of selectors) {
      for (const sel of group.split(",").map((s) => s.trim())) {
        expect(sel.startsWith(":root:root"), sel).toBe(true);
      }
    }
  });

  it("reflows the board columns with auto-fit and keeps the footer on one row", () => {
    expect(css).toContain("repeat(auto-fit, minmax(220px, 1fr))");
    expect(css).toMatch(/\.slate-card__acts \{[^}]*flex-wrap: nowrap;/);
  });
});

describe("slates.css", () => {
  const raw = strip(read("../slates.css"));
  const phone = blocks(raw, /max-width:\s*860px|pointer:\s*coarse/);
  const base = phone.reduce((acc, b) => acc.replace(b, ""), raw);

  it("has no sub-12px font shorthand or font-size outside the phone blocks", () => {
    const bad = base.split("\n").filter((l) => /font(-size)?:/.test(l) && /(?<![\d.])(\d|1[01])(\.\d+)?px/.test(l));
    expect(bad).toEqual([]);
    expect(base).not.toMatch(/font:[^;]*\s(12\.5|13\.5)px/);
  });

  it("has no hex or rgb fallback inside var()", () => {
    expect(raw).not.toMatch(/var\(--[a-z0-9-]+,\s*(#|rgba?\()/);
  });
});
