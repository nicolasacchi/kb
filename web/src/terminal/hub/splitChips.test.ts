// DK-HUB - the chip cap's pure split.
import { describe, expect, it } from "vitest";
import { MAX_INLINE_CHIPS, splitChips } from "./splitChips";

const nine = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];

describe("splitChips", () => {
  it("keeps everything inline at or under the cap", () => {
    expect(splitChips(nine.slice(0, 6), null)).toEqual({ shown: nine.slice(0, 6), more: [] });
    expect(splitChips([], null)).toEqual({ shown: [], more: [] });
  });

  it("caps at six inline and moves the rest, in order, to the menu", () => {
    expect(MAX_INLINE_CHIPS).toBe(6);
    expect(splitChips(nine, null)).toEqual({ shown: nine.slice(0, 6), more: ["g", "h", "i"] });
  });

  it("never hides the active project: it takes the last inline slot and the displaced chip moves to the menu", () => {
    const r = splitChips(nine, "h");
    expect(r.shown).toEqual(["a", "b", "c", "d", "e", "h"]);
    expect(r.more).toEqual(["f", "g", "i"]);
    expect(r.shown.length).toBe(6);
  });

  it("an active project already inline, or an unknown one, changes nothing", () => {
    expect(splitChips(nine, "b").shown).toEqual(nine.slice(0, 6));
    expect(splitChips(nine, "zzz").shown).toEqual(nine.slice(0, 6));
  });
});
