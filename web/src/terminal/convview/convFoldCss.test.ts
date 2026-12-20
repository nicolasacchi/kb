// MINORSPA (CONVFOLD) - the scroller leaves scroll anchoring to the list's own toggle logic, pinned as
// source (jsdom has no layout; the real behaviour is the e2e fold test).

import { describe, expect, it } from "vitest";

const nodeFs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
const dir = decodeURIComponent(new URL("./", import.meta.url).pathname);
const css = nodeFs.readFileSync(dir + "convview.css", "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

describe("convview.css", () => {
  it("turns the browser's scroll anchoring off on .kb-convview__scroll", () => {
    const at = css.indexOf(".kb-convview__scroll {");
    expect(at).toBeGreaterThanOrEqual(0);
    expect(css.slice(at, css.indexOf("}", at))).toContain("overflow-anchor: none");
  });
});
