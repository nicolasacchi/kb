// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PALETTE_CHORDS, resetPaletteChordForTest, setPaletteChord } from "../commands/palette/paletteChord";
import { JUMP_CHORD_KEY, getJumpChord, isSizeKey, jumpChordFor, jumpChordText, resetJumpChordForTest, setJumpChord, sizeKeyText } from "./jumpChord";

const clear = (): void => {
  vi.restoreAllMocks();
  localStorage.clear();
  resetPaletteChordForTest();
  resetJumpChordForTest();
};
beforeEach(clear);
afterEach(clear);

describe("the key of the list of terminals", () => {
  it("is Alt+J by default, and an unknown stored value reads as that", () => {
    expect(getJumpChord()).toBe("alt+j");
    localStorage.setItem(JUMP_CHORD_KEY, "ctrl+q");
    expect(getJumpChord()).toBe("alt+j");
    expect(jumpChordText("alt+j")).toBe("Alt+J");
    expect(jumpChordText("off")).toBeNull();
  });

  it("is never the palette's, whatever the two are set to; Off stays Off", () => {
    for (const wish of PALETTE_CHORDS)
      for (const palette of PALETTE_CHORDS) {
        const got = jumpChordFor(wish, palette);
        if (wish === "off") expect(got).toBe("off");
        else {
          expect(got, `${wish} / ${palette}`).not.toBe("off");
          expect(got, `${wish} / ${palette}`).not.toBe(palette);
          if (wish !== palette) expect(got).toBe(wish);
        }
      }
  });

  it("an older Alt+J of the palette keeps the palette; the list takes the first free key, and Alt+J when it is left", () => {
    setPaletteChord("alt+j");
    expect(getJumpChord()).toBe("alt+;");
    setPaletteChord("alt+k");
    expect(getJumpChord()).toBe("alt+j");
  });

  it("the palette's key is refused, another one is kept", () => {
    expect(setJumpChord("alt+k")).toBe(false);
    expect(getJumpChord()).toBe("alt+j");
    expect(setJumpChord("alt+p")).toBe(true);
    expect(getJumpChord()).toBe("alt+p");
    expect(localStorage.getItem(JUMP_CHORD_KEY)).toBe("alt+p");
  });

  it("the left column's size has the same key with Shift, and none where a program needs that one", () => {
    expect(PALETTE_CHORDS.map(sizeKeyText)).toEqual(["Alt+Shift+K", "Alt+Shift+J", null, "Alt+Shift+/", "Alt+Shift+;", null]);
    const key = (code: string, over: object = {}): boolean =>
      isSizeKey({ code, altKey: true, shiftKey: true, ctrlKey: false, metaKey: false, ...over });
    expect([key("KeyJ"), key("KeyJ", { shiftKey: false }), key("KeyJ", { ctrlKey: true }), key("KeyJ", { isComposing: true }), key("KeyK")]).toEqual([true, false, false, false, false]);
    setJumpChord("alt+/");
    expect([key("Slash"), key("KeyJ")]).toEqual([true, false]);
    setJumpChord("alt+p");
    expect(key("KeyP")).toBe(false);
  });

  it("without storage the choice holds for the page", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("full");
    });
    setJumpChord("alt+/");
    expect(getJumpChord()).toBe("alt+/");
  });
});
