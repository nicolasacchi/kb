// SHELL-2 source pins for the phone CSS sweep: what was deleted from mobile.css stays gone, what is still
// referenced stays, touch targets use the token, and every phone-file selector carries :root:root.
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
  readdirSync(path: string): string[];
};
const dir = (rel: string): string =>
  decodeURIComponent(new URL(rel, import.meta.url).pathname);
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, "");
const read = (rel: string): string => strip(fs.readFileSync(dir(rel), "utf8"));

describe("SHELL-2 mobile.css sweep", () => {
  const mobile = read("../mobile.css");

  it("the dead sheet head and grab pill rules are gone from mobile.css", () => {
    expect(mobile).not.toContain(".kb-pinsp__sheet-head");
    expect(mobile).not.toContain(".kb-pinsp__grab");
  });

  it("the 85vh sheet height, the 48 px FAB size and the FAB shelf padding are gone", () => {
    const sheet = mobile.match(/\.detail--with-inspector \.kb-pinsp,[^{]*\{([^}]*)\}/);
    expect(sheet).not.toBeNull();
    expect(sheet![1]).not.toMatch(/\bheight: min\(/);
    expect(mobile).not.toMatch(/\.kb-immersive-toggle \{[^}]*width: 48px/);
    expect(mobile).not.toContain(":has(> .kb-immersive-toggle)");
  });

  it("the still-referenced shelf rules are kept", () => {
    expect(mobile).toContain(".kb-immersive-toggle {");
    expect(mobile).toContain(".kb-immersive-toggle.is-on");
    expect(mobile).toContain(".detail--inspector-open .kb-immersive-toggle");
    expect(mobile).toContain(".kb-pinsp-scrim {");
    expect(mobile).toContain(".kb-pinsp-scrim.is-open");
    expect(mobile).toMatch(/\.detail--with-inspector \.kb-pinsp,/);
  });

  it("a file of the folder keeps its grid under a finger, and a long session name its ellipsis", () => {
    const tools = read("./reader-tools.css");
    const flex = [...tools.matchAll(/([^{}]*a\[href\][^{}]*)\{([^{}]*)\}/g)].filter(([, , b]) => b!.includes("inline-flex"));
    expect(flex).toHaveLength(1);
    expect(flex[0]![1]).toContain(":not(.kb-pinsp__folder-row)");
    expect(tools).toMatch(/\.kb-pinsp__written a\[href\]\s*\{\s*display: block/);
  });

  it("the first request has no scroller of its own inside the panel's", () => {
    for (const name of ["text", "diff"]) {
      const rule = read("../chrome.css").match(new RegExp(`\\.kb-promptpanel__${name} \\{([^}]*)\\}`))![1];
      expect(rule).not.toMatch(/max-height|overflow:/);
    }
  });

  it("the reader panel's own tabs, sheet head and closed strip are gone: the shared frame draws them", () => {
    for (const css of [read("../chrome.css"), read("../desk/reader.css"), read("./reader-tools.css")]) {
      expect(css).not.toMatch(/\.kb-pinsp__(itab|rail|sheet-|grab|head|collapse|expand)/);
    }
  });

  it("no 36 px or 40 px touch literal remains; the token replaces them", () => {
    expect(mobile).not.toMatch(/\b(36|40)px/);
    expect(mobile).toMatch(/\.kb-drawer__close \{[^}]*width: var\(--touch-min\)/);
    expect(mobile).toMatch(/\.kb-side__dates button \{\s*min-height: var\(--touch-min\)/);
    expect(mobile).toMatch(/\.cme__tb-btn \{\s*min-width: var\(--touch-min\);\s*min-height: var\(--touch-min\)/);
    expect(mobile).toMatch(/\.kb-ctxbar__back \{\s*min-height: var\(--touch-min\)/);
  });
});

describe("phone/*.css convention", () => {
  const files = fs.readdirSync(dir("./")).filter((f) => f.endsWith(".css"));

  it("every phone file is found", () => {
    expect(files.length).toBeGreaterThan(8);
  });

  it("every selector in every phone file starts with :root:root", () => {
    for (const f of files) {
      const css = read(`./${f}`);
      // Selector preludes: text before a `{` that is not an at-rule line.
      const preludes = [...css.matchAll(/(?:^|[}{;])\s*([^{}@;]+?)\s*\{/g)].map((m) => m[1]);
      for (const prelude of preludes) {
        for (const sel of prelude.split(",")) {
          const t = sel.trim();
          if (!t) continue;
          // keyframe steps (from/to/NN%) are not selectors.
          if (/^(from|to|\d+(\.\d+)?%)$/.test(t)) continue;
          expect(`${f}: ${t}`.startsWith(`${f}: :root:root`)).toBe(true);
        }
      }
    }
  });
});
