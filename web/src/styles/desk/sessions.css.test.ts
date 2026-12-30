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

  // GLANCE4 - the By folder Now band uses the height it has.
  const rule = (sel: string): string => {
    const i = css.indexOf(`:root:root ${sel} {`);
    expect(i, sel).toBeGreaterThanOrEqual(0);
    return css.slice(i, css.indexOf("}", i));
  };

  it("bounds the Now band by the viewport, never by a fixed pixel or 45vh cap", () => {
    const band = rule(".kb-nowf");
    expect(band).toMatch(/max-height:\s*calc\(100dvh - var\(--kb-now-chrome\)\)/);
    expect(band).toMatch(/--kb-now-chrome:\s*\d+px;/);
    expect(band).not.toMatch(/max-height:\s*\d+px/);
    expect(band).not.toContain("45vh");
    expect(band).toContain("overflow-y: auto");
    expect(band).toContain("flex: 0 0 auto");
  });

  it("keeps the band's counts bar sticky at the top", () => {
    const top = rule(".kb-nowf__top");
    expect(top).toContain("position: sticky");
    expect(top).toContain("top: 0");
  });

  it("lays whole folder groups out in columns from 1280px, nested in the one 861px block", () => {
    const wide = blocks(css.slice(css.indexOf("@media (min-width: 861px) {") + 10), /min-width:\s*1280px/);
    expect(wide).toHaveLength(1);
    expect(wide[0]).toMatch(/\.kb-nowf__groups \{[^}]*display: grid;/);
    expect(wide[0]).toContain("grid-template-columns: repeat(auto-fill");
    expect(wide[0]).toMatch(/\.kb-nowf__group \{[^}]*break-inside: avoid;/);
  });

  it("makes a row one 32px line with an ellipsised summary and a compact group head", () => {
    expect(rule(".kb-nowf__row")).toContain("min-height: 32px");
    expect(rule(".kb-nowf__line1")).toContain("flex-wrap: nowrap");
    // A working row never wraps; only a blocked row's request block may take a second line.
    expect(rule(".kb-nowf__row")).toContain("flex-wrap: nowrap");
    expect(rule(".kb-nowf__row.is-blocked")).toContain("flex-wrap: wrap");
    const line2 = rule(".kb-nowf__line2");
    expect(line2).toContain("flex: 1 1 0");
    expect(line2).toContain("min-width: 0");
    expect(rule(".kb-nowf__row > .kb-nowf__links")).toContain("flex: none");
    const doing = css.slice(css.indexOf(".kb-nowf__line2 .kb-nowf__doing {"));
    expect(doing.slice(0, doing.indexOf("}"))).toContain("text-overflow: ellipsis");
    expect(rule(".kb-nowf__group-head")).toContain("font-size: var(--fs-sm)");
  });

  it("puts what a session took on its own line under the title, before a request", () => {
    expect(rule(".kb-nowf__row.has-take")).toContain("flex-wrap: wrap");
    const take = rule(".kb-nowf__row > .kb-take-line");
    expect(take).toContain("flex: 0 0 100%");
    expect(take).toContain("order: 2");
    expect(rule(".kb-nowf__row > .kb-nowf__request")).toContain("order: 3");
  });

  it("gives the list the width of an empty details column in a narrow window", () => {
    const narrow = blocks(css.slice(css.indexOf("@media (min-width: 861px) {") + 10), /max-width:\s*1199px/).join("\n");
    expect(narrow).toMatch(/\.kb-ses\[data-rail="empty"\] \{\s*grid-template-columns: minmax\(0, 1fr\);/);
    expect(narrow).toMatch(/\.kb-ses\[data-rail="empty"\] \.kb-ses__rail \{\s*display: none;/);
  });

  it("nothing above the list changes height when late data arrives", () => {
    // The meta line stays one line; below 1200px the view bar is two rows before its selects exist.
    expect(rule(".kb-ses__metaline")).toContain("flex-wrap: nowrap");
    expect(rule(".kb-ses__metaline > .kb-ses__funnel")).toContain("text-overflow: ellipsis");
    const narrow = blocks(css.slice(css.indexOf("@media (min-width: 861px) {") + 10), /max-width:\s*1199px/).join("\n");
    expect(narrow).toMatch(/\.kb-viewbar__cluster:first-child \{\s*flex: 1 0 100%;/);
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
