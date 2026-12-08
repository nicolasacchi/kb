// PHUIPOL1 - the footer info control's stylesheet contract, pinned as source: no raw font-size literal in
// the polish rules and the footer height token unchanged (jsdom has no layout).

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (f: string): string => fs.readFileSync(decodeURIComponent(new URL(f, import.meta.url).pathname), "utf8");
const phoneCss = read("./convphone.css");
const railCss = read("../rail/conversationRail.css");

describe("PHUIPOL1 stylesheet", () => {
  it("keeps the footer one 24 px line and gives the info control a 44 px hit area", () => {
    expect(phoneCss).toContain("--kbcv-footer-h: 24px;");
    const at = phoneCss.indexOf(".kb-convview[data-phone] .kb-convview__footinfo::before");
    expect(at).toBeGreaterThan(0);
    const b = phoneCss.slice(at, phoneCss.indexOf("}", at));
    expect(b).toContain("width: var(--touch-min)");
    expect(b).toContain("height: var(--kbcv-footer-h)");
  });

  it("adds no raw font-size px literal", () => {
    const from = phoneCss.indexOf("PHUIPOL1");
    expect(from).toBeGreaterThan(0);
    expect(phoneCss.slice(from)).not.toMatch(/font-size:\s*\d/);
    expect(railCss.slice(railCss.indexOf("PHUIPOL1"))).not.toMatch(/font-size:\s*\d/);
  });

  it("draws the phone Bookmarks count from data-count", () => {
    expect(railCss).toMatch(/\.kb-convrail__tab \.kb-convrail__bmcount\[data-count\]::after\s*\{\s*content: attr\(data-count\);/);
  });

  it("wraps and right-aligns the footer hint label inside the screen", () => {
    const at = phoneCss.indexOf(".kb-convview[data-phone] .kb-convview__footlabel .kb-longlabel");
    expect(at).toBeGreaterThan(0);
    const b = phoneCss.slice(at, phoneCss.indexOf("}", at));
    expect(b).toContain("white-space: normal");
    expect(b).toContain("max-width: calc(100vw - 2 * var(--pad-2))");
    expect(b).toContain("translate(-100%");
  });
});
