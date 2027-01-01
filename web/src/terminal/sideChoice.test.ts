// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SWITCH_OPEN_KEY } from "./hub/switchModel";
import { COLUMN_KEY, readChosen, readColumn, writeColumn } from "./sideChoice";

beforeEach(() => window.localStorage.clear());
afterEach(() => vi.restoreAllMocks());

describe("the left column's width in this browser", () => {
  it.each<[string | null, string | null, number]>([
    // stored width, stored list from before there were widths, what it is
    [null, null, 84],
    [null, "0", 84],
    [null, "1", 252],
    ["176", "1", 176],
    ["190", null, 190],
    ["20", null, 84],
    ["-5", null, 84],
    ["5000", null, 420],
    ["wide", "1", 84],
    ["", "1", 84],
    ["176.5", null, 84],
  ])("%j with an old %j is %i px", (px, open, want) => {
    if (px !== null) window.localStorage.setItem(COLUMN_KEY, px);
    if (open !== null) window.localStorage.setItem(SWITCH_OPEN_KEY, open);
    expect(readColumn()).toBe(want);
    expect(readChosen().left).toBe(want);
    // Reading writes nothing.
    expect(window.localStorage.getItem(COLUMN_KEY)).toBe(px);
  });

  it("is kept with what an older kb reads: its list, from the width that shows everything", () => {
    for (const [px, open] of [
      [84, "0"],
      [235, "0"],
      [236, "1"],
      [420, "1"],
    ] as const) {
      writeColumn(px);
      expect([window.localStorage.getItem(COLUMN_KEY), window.localStorage.getItem(SWITCH_OPEN_KEY)]).toEqual([String(px), open]);
      expect(readColumn()).toBe(px);
    }
  });

  it("without storage the column is small and nothing throws", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("no storage");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("no storage");
    });
    expect(readColumn()).toBe(84);
    expect(() => writeColumn(252)).not.toThrow();
  });
});
