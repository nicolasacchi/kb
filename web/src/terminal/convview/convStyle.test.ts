// CVLOOK - the Conversation view's stylesheets: every `--kbcv-*` they read is declared on the
// view, they carry no colour literal, and they never transform or restyle the terminal.

import { describe, expect, it } from "vitest";

const nodeFs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
const dir = decodeURIComponent(new URL("./", import.meta.url).pathname);
const read = (f: string): string => nodeFs.readFileSync(dir + f, "utf8");
const CSS = ["convview.css", "convMarkdown.css", "convFind.css"].map((f) => [f, read(f)] as const);
const all = CSS.map(([, s]) => s).join("\n");

describe("convview stylesheets", () => {
  it("every var(--kbcv-*) is declared in convview.css", () => {
    const declared = new Set([...read("convview.css").matchAll(/(--kbcv-[a-z0-9-]+)\s*:/g)].map((m) => m[1]));
    const used = new Set([...all.matchAll(/var\((--kbcv-[a-z0-9-]+)/g)].map((m) => m[1]));
    expect(used.size).toBeGreaterThan(10);
    for (const name of used) expect(declared.has(name), name).toBe(true);
  });

  it("declares the full ANSI 16 and the theme-set properties convTheme.ts writes", () => {
    const css = read("convview.css");
    for (let i = 0; i < 16; i += 1) expect(css).toContain(`--kbcv-ansi-${i}:`);
    for (const n of ["--kbcv-bg", "--kbcv-fg", "--kbcv-accent", "--kbcv-sel", "--kbcv-font-size"]) expect(css).toContain(`${n}:`);
  });

  it("carries no hex or rgb colour literal and no z-index number", () => {
    for (const [f, s] of CSS) {
      const code = s.replace(/\/\*[\s\S]*?\*\//g, "");
      expect(/#[0-9a-fA-F]{3,8}\b/.test(code), `${f} hex`).toBe(false);
      expect(/rgba?\(/.test(code), `${f} rgb`).toBe(false);
      expect(/z-index:\s*\d/.test(code), `${f} z-index`).toBe(false);
    }
  });

  it("never sets a transform on, or selects, the terminal", () => {
    for (const [f, s] of CSS) {
      const code = s.replace(/\/\*[\s\S]*?\*\//g, "");
      for (const block of code.split("}")) {
        const [sel, body] = block.split("{");
        if (!body) continue;
        if (/\.xterm|kb-term__view/.test(sel)) expect(/transform/.test(body), `${f}: ${sel.trim()}`).toBe(false);
      }
      expect(/\.xterm|kb-term__view/.test(code), f).toBe(false);
    }
  });

  it("the kind chips are one strip that scrolls sideways, with a narrow-width rule", () => {
    const css = read("convview.css").replace(/\/\*[\s\S]*?\*\//g, "");
    const strip = /\.kb-convview__chips\s*\{([^}]*)\}/.exec(css);
    expect(strip).not.toBeNull();
    expect(strip![1]).toMatch(/overflow-x:\s*auto/);
    expect(css).toMatch(/@media \(max-width: \d+px\)/);
    // The bar never wraps to a second row.
    expect(/\.kb-convview__bar\s*\{[^}]*flex-wrap:\s*nowrap/.test(css)).toBe(true);
  });

  it("the Latest pill is in flow (never absolutely positioned over the list)", () => {
    const css = read("convview.css").replace(/\/\*[\s\S]*?\*\//g, "");
    const latest = /\.kb-convview__latest\s*\{([^}]*)\}/.exec(css);
    expect(latest).not.toBeNull();
    expect(latest![1]).not.toMatch(/position:\s*absolute/);
    expect(css).toMatch(/\.kb-convview__tail\s*\{[^}]*min-height:\s*var\(--kbcv-latest-clear\)/);
  });

  it("the three role markers share one column and size", () => {
    const css = read("convview.css").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(css).toMatch(/\[data-kb-kind="claude"\]::before\s*\{[^}]*left:\s*var\(--kbcv-dot-left\)[^}]*width:\s*var\(--kbcv-dot\)/);
    expect(css).toMatch(/\.kb-cvtool__dot\s*\{[^}]*var\(--kbcv-dot-left\)[^}]*width:\s*var\(--kbcv-dot\)/);
  });
});
