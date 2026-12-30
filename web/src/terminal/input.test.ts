// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { clipboardAction, inputLabel, isPlainCopy, scrolledUp, selectionCovered, type KeyLike, type SelectionTerm } from "./input";

const key = (o: Partial<KeyLike>): KeyLike => ({
  type: "keydown",
  key: "c",
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: false,
  ...o,
});

describe("clipboardAction", () => {
  it("Ctrl/Cmd+C copies only with a selection; without one it is ^C", () => {
    expect(clipboardAction(key({ ctrlKey: true }), true)).toBe("copy");
    expect(clipboardAction(key({ metaKey: true }), true)).toBe("copy");
    expect(clipboardAction(key({ ctrlKey: true }), false)).toBe("pass");
    expect(clipboardAction(key({ metaKey: true }), false)).toBe("pass");
  });

  it("Ctrl/Cmd+V pastes, with a selection or without one", () => {
    expect(clipboardAction(key({ ctrlKey: true, key: "v" }), true)).toBe("paste");
    expect(clipboardAction(key({ ctrlKey: true, key: "v" }), false)).toBe("paste");
    expect(clipboardAction(key({ metaKey: true, key: "v" }), false)).toBe("paste");
    expect(clipboardAction(key({ ctrlKey: true, key: "v", type: "keyup" }), false)).toBe("pass");
  });

  it("a program that keeps the key gets Ctrl/Cmd+V, never Ctrl/Cmd+Shift+V; nobody pastes with Alt", () => {
    expect(clipboardAction(key({ ctrlKey: true, key: "v" }), false, true)).toBe("pass");
    expect(clipboardAction(key({ metaKey: true, key: "v" }), false, true)).toBe("pass");
    expect(clipboardAction(key({ ctrlKey: true, shiftKey: true, key: "V" }), false, true)).toBe("paste");
    expect(clipboardAction(key({ ctrlKey: true }), true, true)).toBe("copy");
    for (const keeps of [false, true]) {
      expect(clipboardAction(key({ ctrlKey: true, altKey: true, key: "v" }), false, keeps)).toBe("pass");
      expect(clipboardAction(key({ ctrlKey: true, altKey: true, shiftKey: true, key: "V" }), false, keeps)).toBe("pass");
    }
  });

  it("Ctrl/Cmd+Shift+C always copies, Ctrl/Cmd+Shift+V always pastes", () => {
    expect(clipboardAction(key({ ctrlKey: true, shiftKey: true }), false)).toBe("copy");
    expect(clipboardAction(key({ ctrlKey: true, shiftKey: true, key: "C" }), true)).toBe("copy");
    expect(clipboardAction(key({ metaKey: true, shiftKey: true, key: "v" }), false)).toBe("paste");
    expect(clipboardAction(key({ ctrlKey: true, shiftKey: true, key: "V" }), true)).toBe("paste");
  });

  it("everything else passes: plain keys, Alt chords, keyup and keypress, other Ctrl keys", () => {
    expect(clipboardAction(key({}), true)).toBe("pass");
    expect(clipboardAction(key({ ctrlKey: true, altKey: true }), true)).toBe("pass");
    expect(clipboardAction(key({ ctrlKey: true, type: "keyup" }), true)).toBe("pass");
    expect(clipboardAction(key({ ctrlKey: true, type: "keypress" }), true)).toBe("pass");
    expect(clipboardAction(key({ ctrlKey: true, key: "d" }), true)).toBe("pass");
    expect(clipboardAction(key({ key: "v" }), true)).toBe("pass");
  });
});

describe("input chip and scroll", () => {
  it("names where keys go", () => {
    expect(inputLabel(true)).toBe("typing");
    expect(inputLabel(false)).toBe("click to type");
  });

  it("scrolled up only when the viewport is above the live bottom", () => {
    expect(scrolledUp({ viewportY: 10, baseY: 100 })).toBe(true);
    expect(scrolledUp({ viewportY: 100, baseY: 100 })).toBe(false);
    expect(scrolledUp({ viewportY: 0, baseY: 0 })).toBe(false);
  });
});

describe("a selection under the Conversation view", () => {
  // 10 rows of 20 px, the screen at the top of the window; the buffer is scrolled by 100 rows.
  const term = (start: number, end: number, endX = 3): SelectionTerm => {
    const element = document.createElement("div");
    const screen = document.createElement("div");
    screen.className = "xterm-screen";
    screen.getBoundingClientRect = () => ({ top: 0, height: 200 }) as DOMRect;
    element.appendChild(screen);
    return { rows: 10, element, buffer: { active: { viewportY: 100 } }, getSelectionPosition: () => ({ start: { x: 0, y: start }, end: { x: endX, y: end } }) };
  };

  it("is covered only when its last row is above the view's end", () => {
    expect(selectionCovered(term(101, 102), 100)).toBe(true);
    expect(selectionCovered(term(50, 60), 100)).toBe(true);
    expect(selectionCovered(term(101, 105), 100)).toBe(false);
    expect(selectionCovered(term(108, 108), 100)).toBe(false);
    // It ends before the first column of the first visible row.
    expect(selectionCovered(term(103, 105, 0), 100)).toBe(true);
    expect(selectionCovered(term(101, 102), null)).toBe(false);
  });

  it("only a plain Ctrl or Cmd+C drops it", () => {
    expect(isPlainCopy(key({ ctrlKey: true }))).toBe(true);
    expect(isPlainCopy(key({ metaKey: true }))).toBe(true);
    expect(isPlainCopy(key({ ctrlKey: true, shiftKey: true }))).toBe(false);
    expect(isPlainCopy(key({ ctrlKey: true, type: "keyup" }))).toBe(false);
    expect(isPlainCopy(key({}))).toBe(false);
  });
});
