// TERMUI - the title bar's fold model: widths in, the folded ids out.
import { describe, expect, it } from "vitest";
import { foldBar, toolsWidth, type FoldItem } from "./barFold";
import { BAR_VERBS } from "./moreVerbs";

const RULE = 9;
const item = (id: string, group: string, keep: number, width = 24): FoldItem => ({ id, group, width, keep });

describe("toolsWidth", () => {
  it("is the icons' widths plus one rule per boundary between groups", () => {
    expect(toolsWidth([], RULE)).toBe(0);
    expect(toolsWidth([item("a", "g1", 0)], RULE)).toBe(24);
    expect(toolsWidth([item("a", "g1", 0), item("b", "g1", 0)], RULE)).toBe(48);
    expect(toolsWidth([item("a", "g1", 0), item("b", "g2", 0)], RULE)).toBe(24 + RULE + 24);
    expect(toolsWidth([item("a", "g1", 0), item("b", "g2", 0, 40), item("c", "g3", 0)], RULE)).toBe(24 + RULE + 40 + RULE + 24);
  });
});

describe("foldBar", () => {
  const bar = [item("x", "view", 3), item("y", "view", 5), item("z", "grid", 1), item("more", "tail", 0), item("close", "tail", 0)];

  it("folds nothing while everything fits, exactly at the fit as well", () => {
    const all = toolsWidth(bar, RULE);
    expect(foldBar(bar, all, RULE)).toEqual([]);
    expect(foldBar(bar, all + 500, RULE)).toEqual([]);
  });

  it("folds one icon at a time, the highest keep number first", () => {
    const all = toolsWidth(bar, RULE);
    expect(foldBar(bar, all - 1, RULE)).toEqual(["y"]);
    expect(foldBar(bar, all - 24, RULE)).toEqual(["y"]);
    expect(foldBar(bar, all - 25, RULE)).toEqual(["y", "x"]);
  });

  it("counts the rule a group gives back when its last icon folds", () => {
    // Folding x after y empties the view group: its 24 px AND the rule to the next group are freed.
    const afterBoth = toolsWidth(bar.filter((i) => i.id !== "x" && i.id !== "y"), RULE);
    expect(afterBoth).toBe(toolsWidth(bar, RULE) - 48 - RULE);
    expect(foldBar(bar, afterBoth, RULE)).toEqual(["y", "x"]);
    expect(foldBar(bar, afterBoth - 1, RULE)).toEqual(["y", "x", "z"]);
  });

  it("never folds an icon with keep 0, however little room there is", () => {
    expect(foldBar(bar, 0, RULE)).toEqual(["y", "x", "z"]);
    expect(foldBar(bar, -100, RULE)).toEqual(["y", "x", "z"]);
    expect(foldBar([item("more", "tail", 0)], 0, RULE)).toEqual([]);
  });

  it("of two icons with the same keep the one further right folds first", () => {
    const tie = [item("a", "g", 2), item("b", "g", 2), item("c", "g", 0)];
    expect(foldBar(tie, 48, RULE)).toEqual(["b"]);
  });

  it("is a pure function of its inputs: the same widths always give the same answer, so growing back unfolds", () => {
    const all = toolsWidth(bar, RULE);
    const narrow = foldBar(bar, all - 30, RULE);
    expect(foldBar(bar, all - 30, RULE)).toEqual(narrow);
    expect(foldBar(bar, all, RULE)).toEqual([]);
  });

  it("an icon on hold (Fit, while the grid does not match the window) never folds, whatever its keep and however little room", () => {
    const real = BAR_VERBS.map((v): FoldItem => ({ ...item(v.id, v.bar.group, v.bar.keep), hold: v.id === "fit" }));
    // Without the hold Fit is the last to fold; with it Fit is not in the order at all.
    expect(foldBar(real, 0, RULE)).toEqual(["end", "expand", "release", "raw", "conversation", "find", "commands"]);
    expect(foldBar(real, -100, RULE)).not.toContain("fit");
    // The others fold exactly as before, one sooner where Fit's width is now always taken.
    const noFit = real.filter((i) => i.id !== "fit");
    const room = toolsWidth(real, RULE) - 24;
    expect(foldBar(real, room, RULE)).toEqual(foldBar(noFit, room - 24 - RULE, RULE));
    // A hold that ends gives the icon back to its keep number.
    expect(foldBar(real.map((i) => ({ ...i, hold: false })), 0, RULE).at(-1)).toBe("fit");
  });

  it("the real bar: End goes first and Fit last; Full screen, Panels, More, Close and the switcher stay", () => {
    const real = BAR_VERBS.map((v) => item(v.id, v.bar.group, v.bar.keep, v.id === "terminals" ? 28 : 24));
    const all = toolsWidth(real, RULE);
    const order = foldBar(real, 0, RULE);
    expect(order).toEqual(["end", "expand", "release", "raw", "conversation", "find", "commands", "fit"]);
    // One icon at a time as the room shrinks.
    for (let n = 1; n <= order.length; n++) {
      const room = toolsWidth(real.filter((i) => !order.slice(0, n).includes(i.id)), RULE);
      expect(foldBar(real, room, RULE), `room ${room}`).toEqual(order.slice(0, n));
      expect(foldBar(real, room + 1, RULE).length, `room ${room + 1}`).toBeLessThanOrEqual(n);
    }
    expect(foldBar(real, all, RULE)).toEqual([]);
  });
});
