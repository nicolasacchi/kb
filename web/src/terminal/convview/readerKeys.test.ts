import { describe, expect, it } from "vitest";
import { promptKey, readerMove, type ReaderKey } from "./readerKeys";

const key = (k: string, o: Partial<ReaderKey> = {}): ReaderKey => ({ key: k, shiftKey: false, ctrlKey: false, altKey: false, metaKey: false, ...o });
const text = { onControl: false, selection: false };
const held = { onControl: false, selection: true };

describe("readerMove", () => {
  it("is Shift with a page or end key, and nothing else", () => {
    expect(["PageUp", "PageDown", "Home", "End"].map((k) => readerMove(key(k, { shiftKey: true })))).toEqual(["pageUp", "pageDown", "start", "end"]);
    expect(readerMove(key("PageUp"))).toBeNull();
    expect(readerMove(key("PageUp", { shiftKey: true, ctrlKey: true }))).toBeNull();
    expect(readerMove(key("ArrowUp", { shiftKey: true }))).toBeNull();
  });
});

describe("promptKey", () => {
  it("a printable character is typed; a dead key and an input method are handed over", () => {
    for (const k of ["a", "Z", "1", "é", "😀"]) expect(promptKey(key(k), text), k).toBe("type");
    for (const k of ["Dead", "Process"]) expect(promptKey(key(k), text), k).toBe("hand");
  });

  it("a named key and a shortcut are not the prompt's", () => {
    for (const k of ["Enter", "Tab", "Escape", "ArrowDown", "Shift", "Backspace"]) expect(promptKey(key(k), held), k).toBeNull();
    expect(promptKey(key("c", { ctrlKey: true }), held)).toBeNull();
    expect(promptKey(key("a", { metaKey: true }), held)).toBeNull();
  });

  it("Alt with a letter is a shortcut and leaves the selection alone; a character Option typed is text", () => {
    for (const k of ["b", "F", "3", " "]) expect(promptKey(key(k, { altKey: true }), held), k).toBeNull();
    for (const k of ["å", "@"]) expect(promptKey(key(k, { altKey: true }), held), k).toBe("type");
  });

  it("the paste chords are handed over", () => {
    expect(promptKey(key("v", { ctrlKey: true }), held)).toBe("hand");
    expect(promptKey(key("V", { ctrlKey: true, shiftKey: true }), held)).toBe("hand");
    expect(promptKey(key("v", { metaKey: true }), held)).toBe("hand");
    expect(promptKey(key("Insert", { shiftKey: true }), held)).toBe("hand");
    expect(promptKey(key("Insert"), held)).toBeNull();
  });

  it("a character typed with AltGr (Ctrl and Alt on some systems) is text", () => {
    const altGraph = { ctrlKey: true, altKey: true, getModifierState: (n: string) => n === "AltGraph" };
    for (const k of ["@", "q"]) expect(promptKey(key(k, altGraph), held), k).toBe("type");
  });

  it("Space and / keep their use in the reader until text is selected; Space on a control always presses it", () => {
    expect(promptKey(key(" "), text)).toBeNull();
    expect(promptKey(key("/"), text)).toBeNull();
    expect(promptKey(key(" "), held)).toBe("type");
    expect(promptKey(key("/"), held)).toBe("type");
    expect(promptKey(key(" "), { onControl: true, selection: true })).toBeNull();
  });
});
