import { describe, expect, it } from "vitest";
import { GALLERY_IDS_CAP, isOverIdsCap } from "./idsPivot";

// invariant:35
describe("isOverIdsCap", () => {
  it("is false at and under the cap, true over it", () => {
    expect(isOverIdsCap(Array.from({ length: GALLERY_IDS_CAP }, (_, i) => `id${i}`))).toBe(
      false,
    );
    expect(
      isOverIdsCap(Array.from({ length: GALLERY_IDS_CAP + 1 }, (_, i) => `id${i}`)),
    ).toBe(true);
  });

  it("is false for an empty set", () => {
    expect(isOverIdsCap([])).toBe(false);
  });
});
