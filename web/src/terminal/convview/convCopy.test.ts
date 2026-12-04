import { describe, expect, it } from "vitest";
import { convCopyAction, selectionInsideView } from "./convCopy";

const ev = (o: Partial<Parameters<typeof convCopyAction>[0]> = {}) => ({
  type: "keydown",
  key: "c",
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: false,
  ...o,
});

describe("convCopyAction", () => {
  it("Ctrl+C and Cmd+C with a selection in view copy", () => {
    expect(convCopyAction(ev({ ctrlKey: true }), true)).toBe("copy");
    expect(convCopyAction(ev({ metaKey: true }), true)).toBe("copy");
  });
  it("Shift variants copy too (either key case)", () => {
    expect(convCopyAction(ev({ ctrlKey: true, shiftKey: true, key: "C" }), true)).toBe("copy");
    expect(convCopyAction(ev({ metaKey: true, shiftKey: true, key: "C" }), true)).toBe("copy");
  });
  it("no selection in view never copies (the chord is left alone)", () => {
    expect(convCopyAction(ev({ ctrlKey: true }), false)).toBeNull();
  });
  it("plain c, Alt, Ctrl+Meta, keyup and other keys are null", () => {
    expect(convCopyAction(ev(), true)).toBeNull();
    expect(convCopyAction(ev({ ctrlKey: true, altKey: true }), true)).toBeNull();
    expect(convCopyAction(ev({ ctrlKey: true, metaKey: true }), true)).toBeNull();
    expect(convCopyAction(ev({ ctrlKey: true, type: "keyup" }), true)).toBeNull();
    expect(convCopyAction(ev({ ctrlKey: true, key: "v" }), true)).toBeNull();
  });
});

describe("selectionInsideView", () => {
  const inside = new Set(["a", "b"]);
  const root = { contains: (n: string) => inside.has(n) };
  it("null selection, null root or collapsed selection is false", () => {
    expect(selectionInsideView(null, root)).toBe(false);
    expect(selectionInsideView({ isCollapsed: false, anchorNode: "a", focusNode: "b" }, null)).toBe(false);
    expect(selectionInsideView({ isCollapsed: true, anchorNode: "a", focusNode: "a" }, root)).toBe(false);
  });
  it("a missing end or an end outside the view is false", () => {
    expect(selectionInsideView({ isCollapsed: false, anchorNode: null, focusNode: "b" }, root)).toBe(false);
    expect(selectionInsideView({ isCollapsed: false, anchorNode: "a", focusNode: "z" }, root)).toBe(false);
    expect(selectionInsideView({ isCollapsed: false, anchorNode: "z", focusNode: "b" }, root)).toBe(false);
  });
  it("both ends inside is true", () => {
    expect(selectionInsideView({ isCollapsed: false, anchorNode: "a", focusNode: "b" }, root)).toBe(true);
  });
});
