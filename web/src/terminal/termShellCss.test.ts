// BA11Y — the rail's focus rings, pinned as source (jsdom has no layout or paint).
// Node environment on purpose, like vis2Css.test.ts.

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const css = fs
  .readFileSync(decodeURIComponent(new URL("./termShell.css", import.meta.url).pathname), "utf8")
  .replace(/\/\*[\s\S]*?\*\//g, "");

/** The body of the rule whose selector list ends with `sel`. */
function rule(sel: string): string {
  const esc = sel.replace(/[.*+?^${}()|[\]\\#>~]/g, "\\$&");
  return new RegExp(`(?:^|[},])\\s*${esc}\\s*\\{([^}]*)\\}`, "m").exec(css)?.[1] ?? "";
}

describe("rail focus rings", () => {
  it("every rail control has a 2 px accent ring", () => {
    const ring = rule(".kb-termshell__panel:focus-visible");
    expect(ring).toMatch(/outline:\s*2px solid var\(--accent\)/);
    for (const c of ["tab", "toggle", "handle", "shrink"]) {
      expect(css, c).toMatch(new RegExp(`\\.kb-termshell__${c}:focus-visible,`));
    }
  });

  it("the selected tab's ring stands off its accent border instead of sitting on it", () => {
    // The selected tab is accent-bordered at rest: an inset accent ring on it is no visible change.
    expect(css).toMatch(/\.kb-termshell__tab\[aria-selected="true"\]\s*\{\s*border-color:\s*var\(--accent\)/);
    const off = /outline-offset:\s*(-?\d+)px/.exec(rule('.kb-termshell__tab[aria-selected="true"]:focus-visible'))?.[1];
    expect(off, "the selected tab's own outline-offset").toBeDefined();
    expect(Number(off)).toBeGreaterThan(0);
    // It comes after the shared ring rule, so it wins at equal specificity or better.
    expect(css.indexOf('.kb-termshell__tab[aria-selected="true"]:focus-visible')).toBeGreaterThan(css.indexOf(".kb-termshell__panel:focus-visible"));
  });
});
