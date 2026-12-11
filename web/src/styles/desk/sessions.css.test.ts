// DK-SESS-A - source-text checks for the sessions stylesheets: the desktop rules' shape, and the type and token
// hygiene of the base file (no sub-12px type outside the phone blocks, no hex fallbacks in var()).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};
const read = (rel: string): string => fs.readFileSync(new URL(rel, import.meta.url), "utf8");
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, "");

/** The text of every top-level `@media` block whose query matches `want`, braces matched. */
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

describe("desk/sessions.css", () => {
  const css = strip(read("./sessions.css"));

  it("has every rule inside one min-width: 861px block, each selector written :root:root", () => {
    const open = css.indexOf("@media (min-width: 861px) {");
    expect(open).toBeGreaterThanOrEqual(0);
    expect(css.slice(0, open).trim()).toBe("");
    const inner = css.slice(open + "@media (min-width: 861px) {".length, css.lastIndexOf("}"));
    const selectors = [...inner.matchAll(/(^|[{}])\s*([^{}@]+)\{/g)].map((m) => m[2].trim()).filter((s) => s !== "");
    expect(selectors.length).toBeGreaterThan(20);
    for (const group of selectors) {
      for (const sel of group.split(",").map((s) => s.trim())) {
        expect(sel.startsWith(":root:root"), sel).toBe(true);
      }
    }
  });

  it("clamps the rail column and puts the two-column session page at 1200px", () => {
    expect(css).toContain("clamp(320px, 26vw, 440px)");
    const wide = blocks(css.slice(css.indexOf("@media (min-width: 861px) {") + 10), /min-width:\s*1200px/);
    expect(wide).toHaveLength(1);
    expect(wide[0]).toContain(".kb-sp__cols");
    expect(wide[0]).toContain("grid-template-columns");
    expect(wide[0]).toContain("position: sticky");
    // Below 1200 the wrappers dissolve, so the old single column and its reading order come back.
    expect(css).toMatch(/\.kb-sp__cols,\s*:root:root \.kb-sp__main \{\s*display: contents;/);
  });

  it("reveals Follow on hover, focus-within and the cursor row, and always on a coarse pointer", () => {
    expect(css).toMatch(/\.kb-ses__row-follow \{[^}]*opacity: 0;/);
    const reveal = css.slice(css.indexOf(".kb-ses__row:hover .kb-ses__row-follow"));
    const rule = reveal.slice(0, reveal.indexOf("}"));
    expect(rule).toContain(".kb-ses__row:focus-within .kb-ses__row-follow");
    expect(rule).toContain(".kb-ses__row.is-selected .kb-ses__row-follow");
    const coarse = blocks(css.slice(css.indexOf("@media (min-width: 861px) {") + 10), /pointer:\s*coarse/);
    expect(coarse).toHaveLength(1);
    expect(coarse[0]).toMatch(/\.kb-ses__row-follow \{\s*opacity: 1;/);
  });

  it("marks the cursor row with a 2px accent bar and a focus ring", () => {
    expect(css).toMatch(/\.kb-ses__row\.is-selected \{\s*box-shadow: inset 2px 0 0 var\(--accent\);/);
    expect(css).toMatch(/\.kb-ses__row-btn:focus-visible \{\s*outline: 2px solid var\(--accent\);/);
  });

  it("uses no type-size literal below 12px", () => {
    expect(css).not.toMatch(/font(-size)?:[^;]*[^\d.](\d|1[01])(\.\d+)?px/);
  });
});

describe("sessions.css", () => {
  const raw = strip(read("../sessions.css"));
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
