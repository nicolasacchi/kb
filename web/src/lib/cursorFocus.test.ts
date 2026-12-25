import { describe, expect, it } from "vitest";
import { tabStopIndex } from "./cursorFocus";

describe("tabStopIndex", () => {
  it("is the cursor's item while that is drawn", () => {
    expect(tabStopIndex(7, 0, 0, 20)).toBe(7);
  });

  it("is the first item in sight without a cursor, or when the cursor's item is scrolled away", () => {
    expect(tabStopIndex(-1, 12, 8, 30)).toBe(12);
    expect(tabStopIndex(2, 12, 8, 30)).toBe(12);
  });

  it("is always an item that is drawn", () => {
    expect(tabStopIndex(-1, 0, 8, 30)).toBe(8);
    expect(tabStopIndex(-1, 40, 8, 30)).toBe(30);
    expect(tabStopIndex(-1, 0, 0, -1)).toBe(0);
  });
});
