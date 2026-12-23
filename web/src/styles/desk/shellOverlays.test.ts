// DKSHELLB - source-text checks for the desktop shell overlays: banners, the 100vh sites, Confirm tokens.
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
  readdirSync(url: URL): string[];
  statSync(url: URL): { isDirectory(): boolean };
};
const read = (rel: string): string => fs.readFileSync(new URL(rel, import.meta.url), "utf8");
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, "");

function cssFiles(dirRel: string): string[] {
  const out: string[] = [];
  for (const name of fs.readdirSync(new URL(dirRel, import.meta.url))) {
    const rel = `${dirRel}${name}`;
    if (fs.statSync(new URL(rel, import.meta.url)).isDirectory()) out.push(...cssFiles(`${rel}/`));
    else if (name.endsWith(".css")) out.push(rel);
  }
  return out;
}

describe("desk/shell-overlays.css", () => {
  const css = strip(read("./shell-overlays.css"));

  it("has every rule inside one min-width: 861px block, each selector written :root:root", () => {
    const open = css.indexOf("@media (min-width: 861px) {");
    expect(open).toBeGreaterThanOrEqual(0);
    expect(css.slice(0, open).trim()).toBe("");
    expect(css.trimEnd().endsWith("}")).toBe(true);
    const inner = css.slice(open + "@media (min-width: 861px) {".length, css.lastIndexOf("}"));
    const selectors = [...inner.matchAll(/(^|\})\s*([^{}]+)\{/g)].map((m) => m[2].trim());
    expect(selectors.length).toBeGreaterThan(3);
    for (const group of selectors) {
      for (const sel of group.split(",").map((s) => s.trim())) {
        expect(sel.startsWith(":root:root"), sel).toBe(true);
      }
    }
  });

  it("starts the body below the banners through --notices-h", () => {
    expect(css).toMatch(/\[data-kb-banner\] \.app > \.body\s*\{[^}]*margin-top: var\(--notices-h\)/);
    expect(css).toMatch(/\.body--full\s*\{[^}]*calc\(100% - var\(--notices-h\)\)/);
  });

  it("the phone banner rules sit inside a max-width: 860px block (a desktop attribute cannot reach them)", () => {
    const phone = strip(read("../phone/shell-overlays.css"));
    const at = phone.indexOf("[data-kb-banner]");
    expect(at).toBeGreaterThan(0);
    const before = phone.slice(0, at);
    expect(before.lastIndexOf("@media (max-width: 860px)")).toBeGreaterThanOrEqual(0);
  });
});

describe("100vh - var(--topbar-h) sites", () => {
  it("every one outside mobile.css and phone/ also subtracts --notices-h", () => {
    const files = cssFiles("../").filter((f) => !f.endsWith("/mobile.css") && !f.includes("/phone/"));
    const bare: string[] = [];
    let sites = 0;
    for (const f of files) {
      for (const m of strip(read(f)).matchAll(/calc\(100vh - var\(--topbar-h\)[^;]*\)/g)) {
        sites += 1;
        if (!m[0].includes("var(--notices-h)")) bare.push(`${f}: ${m[0]}`);
      }
    }
    expect(sites).toBeGreaterThanOrEqual(4);
    expect(bare).toEqual([]);
  });
});

describe("app.css Confirm", () => {
  const css = strip(read("../app.css"));
  it("uses the large radius, and the danger button is the page ground's colour on --err, no hex literal", () => {
    expect(css).toMatch(/\.confirm\s*\{[^}]*border-radius: var\(--radius-lg\)/);
    const danger = css.match(/\.confirm__go\.is-danger\s*\{[^}]*\}/)![0];
    expect(danger).toMatch(/background: var\(--err\);\s*color: var\(--bg\);/);
    expect(danger).not.toMatch(/#[0-9a-f]{3,8}\b/i);
  });
  it("keeps every .confirm__* name", () => {
    for (const n of ["title", "body", "input", "cancel", "go", "actions", "field", "hint"]) {
      expect(css, n).toContain(`.confirm__${n}`);
    }
  });
});

describe("chrome.css toasts", () => {
  const css = strip(read("../chrome.css"));
  it("the dismiss X is ghost (no opacity) and reduced motion also covers the viewport", () => {
    const x = css.match(/\.kb-toast__x\s*\{[^}]*\}/)![0];
    expect(x).not.toContain("opacity");
    expect(css).toMatch(/prefers-reduced-motion: reduce\)\s*\{\s*\.kb-toast,\s*\.kb-toasts\s*\{\s*animation: none/);
  });
});
