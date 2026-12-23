import { describe, expect, it } from "vitest";
import {
  TERM_FONT_DEFAULT,
  TERM_FONT_KEY,
  TERM_FONT_MAX,
  TERM_FONT_MIN,
  cleanTermFont,
  readTermFont,
  stepTermFont,
  writeTermFont,
  type StorageLike,
} from "./termFont";

function memory(initial: Record<string, string> = {}): StorageLike & { data: Map<string, string> } {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (k) => data.get(k) ?? null,
    setItem: (k, v) => void data.set(k, v),
    removeItem: (k) => void data.delete(k),
  };
}

const broken: StorageLike = {
  getItem: () => {
    throw new Error("denied");
  },
  setItem: () => {
    throw new Error("quota");
  },
  removeItem: () => {
    throw new Error("denied");
  },
};

describe("termFont: the text size the grid is planned at", () => {
  it("is a whole px from 9 to 24, 14 by default", () => {
    expect([TERM_FONT_MIN, TERM_FONT_MAX, TERM_FONT_DEFAULT]).toEqual([9, 24, 14]);
    for (const ok of [9, 12, 14, 24]) expect(cleanTermFont(ok)).toBe(ok);
    expect(cleanTermFont("16")).toBe(16);
  });

  it("anything else reads as the default: out of bounds, a fraction, not a number", () => {
    for (const bad of [8, 25, 0, -14, 13.5, Number.NaN, Infinity, "13.5", "14px", " 14", "", "1e1", null, undefined, {}, [16], true]) {
      expect(cleanTermFont(bad), String(bad)).toBe(TERM_FONT_DEFAULT);
    }
  });

  it("a step moves one px and stops at the bounds", () => {
    expect(stepTermFont(14, 1)).toBe(15);
    expect(stepTermFont(14, -1)).toBe(13);
    expect(stepTermFont(TERM_FONT_MAX, 1)).toBe(TERM_FONT_MAX);
    expect(stepTermFont(TERM_FONT_MIN, -1)).toBe(TERM_FONT_MIN);
  });

  it("reads what was stored, and the default from an empty or corrupt store", () => {
    expect(readTermFont(memory())).toBe(14);
    expect(readTermFont(memory({ [TERM_FONT_KEY]: "18" }))).toBe(18);
    expect(readTermFont(memory({ [TERM_FONT_KEY]: "99" }))).toBe(14);
    expect(readTermFont(memory({ [TERM_FONT_KEY]: '{"px":18}' }))).toBe(14);
    expect(readTermFont(null)).toBe(14);
  });

  it("stores a size as its number, and the default as nothing stored", () => {
    const store = memory();
    expect(writeTermFont(18, store)).toBe(true);
    expect(store.data.get(TERM_FONT_KEY)).toBe("18");
    expect(writeTermFont(TERM_FONT_DEFAULT, store)).toBe(true);
    expect(store.data.has(TERM_FONT_KEY)).toBe(false);
    // A size that cannot be one is stored as the default too.
    writeTermFont(18, store);
    writeTermFont(40, store);
    expect(store.data.has(TERM_FONT_KEY)).toBe(false);
  });

  it("never throws: a store that refuses reads as the default and reports the write as not taken", () => {
    expect(readTermFont(broken)).toBe(14);
    expect(writeTermFont(18, broken)).toBe(false);
    expect(writeTermFont(18, null)).toBe(false);
  });
});
