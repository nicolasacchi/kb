import { describe, expect, it } from "vitest";
import { rovingIndex, rovingStop } from "./rowKeys";

describe("rovingIndex", () => {
  it("steps by one and stops at the ends", () => {
    expect(rovingIndex("ArrowDown", 0, 3)).toBe(1);
    expect(rovingIndex("ArrowUp", 2, 3)).toBe(1);
    expect(rovingIndex("ArrowDown", 2, 3)).toBeNull();
    expect(rovingIndex("ArrowUp", 0, 3)).toBeNull();
  });

  it("Home and End jump to the ends, and are nothing when already there", () => {
    expect(rovingIndex("Home", 2, 3)).toBe(0);
    expect(rovingIndex("End", 0, 3)).toBe(2);
    expect(rovingIndex("Home", 0, 3)).toBeNull();
    expect(rovingIndex("End", 2, 3)).toBeNull();
  });

  it("ignores other keys and an item that is not in the list", () => {
    expect(rovingIndex("Enter", 1, 3)).toBeNull();
    expect(rovingIndex("ArrowRight", 1, 3)).toBeNull();
    expect(rovingIndex("ArrowDown", -1, 3)).toBeNull();
    expect(rovingIndex("ArrowDown", 0, 0)).toBeNull();
  });
});

describe("rovingStop", () => {
  const ids = ["a", "b", "c"];

  it("prefers the focused item, then the current one, then the first", () => {
    expect(rovingStop(ids, "c", "b")).toBe("c");
    expect(rovingStop(ids, null, "b")).toBe("b");
    expect(rovingStop(ids, null, null)).toBe("a");
  });

  it("skips ids that are no longer listed", () => {
    expect(rovingStop(ids, "gone", "b")).toBe("b");
    expect(rovingStop(ids, "gone", "also-gone")).toBe("a");
    expect(rovingStop([], "a", "a")).toBeNull();
  });
});
