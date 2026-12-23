// CVPHONE2 - the stylesheet contract of the compact mode, pinned as source
// (jsdom has no layout; the real boxes are measured by the phone2 e2e spec).

import { describe, expect, it } from "vitest";
import { CONV_COMPACT_BAR_PX, CONV_COMPACT_LIST_PAD_PX } from "./convState";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const css = fs.readFileSync(decodeURIComponent(new URL("./convview.css", import.meta.url).pathname), "utf8");

/** The declaration block of the LAST rule whose selector list is exactly `sel`. */
function block(sel: string): string {
  const at = css.lastIndexOf(`${sel} {`);
  expect(at, `rule ${sel}`).toBeGreaterThanOrEqual(0);
  return css.slice(at, css.indexOf("}", at));
}

describe("compact mode", () => {
  it("the toolbar is one row of the constant's height", () => {
    expect(block(".kb-convview[data-compact] .kb-convview__bar")).toContain(`height: ${CONV_COMPACT_BAR_PX}px`);
  });
  it("hides the footer and the working banner", () => {
    const b = block(".kb-convview[data-compact] .kb-convview__footer,\n.kb-convview[data-compact] .kb-convview__banner");
    expect(b).toContain("display: none");
  });
  it("the list padding is the constant (top and bottom together)", () => {
    expect(block(".kb-convview[data-compact] .kb-convview__scroll")).toContain(`padding-block: ${CONV_COMPACT_LIST_PAD_PX / 2}px`);
  });
  it("the root does not scroll itself", () => {
    expect(block(".kb-convview[data-compact]")).toContain("overflow: hidden");
  });
});
