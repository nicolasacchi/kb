import { describe, expect, it } from "vitest";
import { CLICK_SLOP_PX, shouldOpenLink, type ClickFacts } from "./linkClick";

const plain: ClickFacts = {
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: false,
  detail: 1,
  selectionAtDown: false,
  selectionNow: false,
  movedPx: 0,
  mouse: "none",
};
const f = (o: Partial<ClickFacts>): ClickFacts => ({ ...plain, ...o });

describe("shouldOpenLink", () => {
  it("a still plain click opens", () => {
    expect(shouldOpenLink(plain)).toBe(true);
  });
  it("Ctrl and Cmd always open, even with mouse reporting, a selection or a drag", () => {
    expect(shouldOpenLink(f({ ctrlKey: true }))).toBe(true);
    expect(shouldOpenLink(f({ metaKey: true }))).toBe(true);
    expect(shouldOpenLink(f({ ctrlKey: true, mouse: "any", selectionNow: true, movedPx: 50, detail: 2 }))).toBe(true);
  });
  it.each(["x10", "vt200", "drag", "any"] as const)("a plain click with mouse mode %s belongs to the application", (mouse) => {
    expect(shouldOpenLink(f({ mouse }))).toBe(false);
  });
  it.each([
    ["shift", { shiftKey: true }],
    ["alt", { altKey: true }],
    ["double click", { detail: 2 }],
    ["triple click", { detail: 3 }],
    ["selection at press", { selectionAtDown: true }],
    ["selection now", { selectionNow: true }],
    ["a drag", { movedPx: CLICK_SLOP_PX + 1 }],
  ] as Array<[string, Partial<ClickFacts>]>)("refuses a plain click with %s", (_n, o) => {
    expect(shouldOpenLink(f(o))).toBe(false);
  });
  it("movement at the slop still opens", () => {
    expect(CLICK_SLOP_PX).toBe(4);
    expect(shouldOpenLink(f({ movedPx: 4 }))).toBe(true);
  });
});
