// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { chordOf } from "../../switcher/switcherKeys";
import {
  DEFAULT_PALETTE_CHORD,
  PALETTE_CHORDS,
  PALETTE_CHORD_KEY,
  getPaletteChord,
  matchesChord,
  paletteChordCode,
  paletteChordLabel,
  resetPaletteChordForTest,
  setPaletteChord,
  type ChordKeyEvent,
} from "./paletteChord";

beforeEach(() => {
  localStorage.clear();
  resetPaletteChordForTest();
});
afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
  resetPaletteChordForTest();
});

const ev = (code: string, over: Partial<ChordKeyEvent> = {}): ChordKeyEvent => ({
  code,
  altKey: true,
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  ...over,
});

describe("paletteChord pref", () => {
  it("defaults to Alt+K and offers exactly the closed set", () => {
    expect(getPaletteChord()).toBe("alt+k");
    expect(DEFAULT_PALETTE_CHORD).toBe("alt+k");
    expect([...PALETTE_CHORDS]).toEqual(["alt+k", "alt+j", "alt+p", "alt+/", "alt+;", "off"]);
  });

  it("an unknown stored value reads as the default", () => {
    localStorage.setItem(PALETTE_CHORD_KEY, "alt+z");
    expect(getPaletteChord()).toBe("alt+k");
  });

  it("set is live and persisted; choosing the default clears the key", () => {
    setPaletteChord("alt+j");
    expect(getPaletteChord()).toBe("alt+j");
    expect(localStorage.getItem(PALETTE_CHORD_KEY)).toBe("alt+j");
    setPaletteChord("off");
    expect(localStorage.getItem(PALETTE_CHORD_KEY)).toBe("off");
    setPaletteChord("alt+k");
    expect(localStorage.getItem(PALETTE_CHORD_KEY)).toBeNull();
    expect(getPaletteChord()).toBe("alt+k");
  });

  it("a throwing storage degrades to the default and keeps the choice in memory", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    expect(getPaletteChord()).toBe("alt+k");
    setPaletteChord("alt+p");
    expect(getPaletteChord()).toBe("alt+p");
  });

  it("labels read as keys", () => {
    expect(paletteChordLabel("alt+k")).toBe("Alt+K");
    expect(paletteChordLabel("alt+/")).toBe("Alt+/");
    expect(paletteChordLabel("off")).toBe("Off");
  });
});

describe("matchesChord", () => {
  it("matches Alt alone on the chord's physical key", () => {
    expect(matchesChord(ev("KeyK"), "alt+k")).toBe(true);
    expect(matchesChord(ev("KeyJ"), "alt+j")).toBe(true);
    expect(matchesChord(ev("Slash"), "alt+/")).toBe(true);
    expect(matchesChord(ev("Semicolon"), "alt+;")).toBe(true);
    expect(matchesChord(ev("KeyK"), "alt+j")).toBe(false);
  });

  it("rejects Ctrl, Meta, Shift, a bare key and composition", () => {
    expect(matchesChord(ev("KeyK", { ctrlKey: true }), "alt+k")).toBe(false);
    expect(matchesChord(ev("KeyK", { metaKey: true }), "alt+k")).toBe(false);
    expect(matchesChord(ev("KeyK", { shiftKey: true }), "alt+k")).toBe(false);
    expect(matchesChord(ev("KeyK", { altKey: false }), "alt+k")).toBe(false);
    expect(matchesChord(ev("KeyK", { isComposing: true }), "alt+k")).toBe(false);
  });

  it("off matches nothing", () => {
    for (const code of ["KeyK", "KeyJ", "KeyP", "Slash", "Semicolon"]) expect(matchesChord(ev(code), "off")).toBe(false);
    expect(paletteChordCode("off")).toBeNull();
  });
});

describe("no member collides with a key the app or the pane needs", () => {
  const taken = [
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "KeyN",
    "Enter",
    "Backspace",
    "Period",
    "KeyB",
    "KeyF",
    "KeyD",
    "KeyU",
    "KeyL",
    "KeyC",
    "KeyT",
    "KeyY",
    ...Array.from({ length: 10 }, (_, i) => `Digit${i}`),
  ];
  it("is disjoint from the switcher chords and the exclusion list", () => {
    for (const c of PALETTE_CHORDS) {
      const code = paletteChordCode(c);
      if (code === null) continue;
      expect(taken, c).not.toContain(code);
      expect(chordOf({ ...ev(code) }), c).toBeNull();
    }
  });
});
