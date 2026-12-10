import { describe, expect, it } from "vitest";
import { treeRowHeight } from "./FileTree";

// PH2-CREAD-B - tree rows: 24 px on desktop; a real 44 px touch target on a phone, and the SAME number for the
// virtualizer stride and the painted height (the old 24 px stride under 40 px rows overlapped).
describe("treeRowHeight", () => {
  it("is 24 on desktop", () => {
    expect(treeRowHeight(false)).toBe(24);
  });
  it("is 44 on a phone", () => {
    expect(treeRowHeight(true)).toBe(44);
  });
});
