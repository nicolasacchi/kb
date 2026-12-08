import { describe, expect, it } from "vitest";
import { menuHandlesKey } from "./Menu";

const open = { open: true, itemFocused: false };
const focused = { open: true, itemFocused: true };
const closed = { open: false, itemFocused: true };

describe("menuHandlesKey", () => {
  it("consumes Escape, arrows, Home and End while open", () => {
    for (const key of ["Escape", "ArrowUp", "ArrowDown", "Home", "End"]) {
      expect(menuHandlesKey({ key }, open), key).toBe(true);
      expect(menuHandlesKey({ key }, focused), key).toBe(true);
    }
  });

  it("consumes Enter and Space only when an item is focused", () => {
    expect(menuHandlesKey({ key: "Enter" }, open)).toBe(false);
    expect(menuHandlesKey({ key: " " }, open)).toBe(false);
    expect(menuHandlesKey({ key: "Enter" }, focused)).toBe(true);
    expect(menuHandlesKey({ key: " " }, focused)).toBe(true);
  });

  it("a closed menu consumes nothing", () => {
    for (const key of ["Escape", "ArrowUp", "ArrowDown", "Home", "End", "Enter", " ", "a"]) {
      expect(menuHandlesKey({ key }, closed), key).toBe(false);
      expect(menuHandlesKey({ key }, { ...closed, typeahead: true }), key).toBe(false);
    }
  });

  it("a printable letter is consumed only when type-ahead is opted in", () => {
    for (const key of ["a", "Z", "1", "/", "g"]) {
      expect(menuHandlesKey({ key }, focused), key).toBe(false);
      expect(menuHandlesKey({ key }, { ...focused, typeahead: false }), key).toBe(false);
      expect(menuHandlesKey({ key }, { ...focused, typeahead: true }), key).toBe(true);
    }
  });

  it("never consumes Tab, modified-key names or other named keys", () => {
    for (const key of ["Tab", "Shift", "Control", "Meta", "Backspace", "ArrowLeft", "ArrowRight", "PageDown"]) {
      expect(menuHandlesKey({ key }, { ...focused, typeahead: true }), key).toBe(false);
    }
  });
});
