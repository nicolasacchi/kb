// TERMUI - the title bar's fold model: widths in, the folded ids out.
import { describe, expect, it } from "vitest";
import { fitBar, foldBar, toolsWidth, type BarFit, type BarText, type FoldItem } from "./barFold";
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

describe("fitBar: the second tier, once every ordinary icon has folded", () => {
  // The bar as the terminal page measures it: 24 px icons, a 40 px switcher (glyph and count), 9 px
  // rules; an 80 px state pill with the gaps of the text side (104 px that never give way), a 24 px
  // harness word with its gap, and a name of 170 px (22ch) that may go down to 77 px (10ch).
  const TEXT: BarText = { fixed: 104, chip: 0, labels: 32, name: 170, nameFloor: 77 };
  const real = (held: boolean): FoldItem[] =>
    BAR_VERBS.map((v) => ({
      id: v.id,
      group: v.bar.group,
      width: v.id === "terminals" ? 40 : 24,
      keep: v.bar.keep,
      last: v.bar.last,
      hold: held && v.id === "fit",
    }));
  const TIER_ONE = ["end", "expand", "release", "raw", "conversation", "find", "commands"];
  /** What the bar takes with this answer: the icons still shown plus the text that is left. */
  const taken = (items: readonly FoldItem[], fit: BarFit, text: BarText = TEXT): number => {
    const name = fit.squeeze.includes("free") ? 0 : fit.squeeze.includes("name") ? text.nameFloor : text.name;
    const labels = fit.squeeze.includes("labels") ? 0 : text.labels;
    const chip = fit.squeeze.includes("chip") ? 0 : text.chip;
    return toolsWidth(items.filter((it) => !fit.fold.includes(it.id)), RULE) + text.fixed + chip + labels + name;
  };
  /** The least any bar can be: More, Close and the text that never gives way. */
  const LEAST = 48 + TEXT.fixed;

  it("leaves the first tier alone while it is enough: no step of the second is taken", () => {
    const items = real(false);
    const wide = toolsWidth(items, RULE) + TEXT.fixed + TEXT.labels + TEXT.name;
    expect(fitBar(items, TEXT, wide, RULE)).toEqual({ fold: [], squeeze: [] });
    expect(fitBar(items, TEXT, wide - 1, RULE)).toEqual({ fold: ["end"], squeeze: [] });
    // Everything the first tier may fold has folded, and the rest fits exactly.
    const all = [...TIER_ONE, "fit"];
    const rest = toolsWidth(items.filter((it) => !all.includes(it.id)), RULE) + TEXT.fixed + TEXT.labels + TEXT.name;
    expect(fitBar(items, TEXT, rest, RULE)).toEqual({ fold: all, squeeze: [] });
  });

  it("then gives up, in order: the chip, the labels, the name down to its floor, the switcher, Full screen, Panels, the name's floor", () => {
    const items = real(false);
    const all = [...TIER_ONE, "fit"];
    // terminals 40 | fullscreen 24 panels 24 | more 24 close 24, two rules: 154 px of icons.
    const base = 154 + TEXT.fixed;
    const steps: Array<[number, BarFit]> = [
      [base + TEXT.labels + TEXT.name, { fold: all, squeeze: [] }],
      [base + TEXT.labels + TEXT.name - 1, { fold: all, squeeze: ["chip", "labels"] }],
      [base + TEXT.name, { fold: all, squeeze: ["chip", "labels"] }],
      [base + TEXT.name - 1, { fold: all, squeeze: ["chip", "labels", "name"] }],
      [base + TEXT.nameFloor, { fold: all, squeeze: ["chip", "labels", "name"] }],
      // The switcher goes with its rule: 49 px.
      [base + TEXT.nameFloor - 1, { fold: [...all, "terminals"], squeeze: ["chip", "labels", "name"] }],
      [base + TEXT.nameFloor - 49, { fold: [...all, "terminals"], squeeze: ["chip", "labels", "name"] }],
      [base + TEXT.nameFloor - 50, { fold: [...all, "terminals", "fullscreen"], squeeze: ["chip", "labels", "name"] }],
      [base + TEXT.nameFloor - 73, { fold: [...all, "terminals", "fullscreen"], squeeze: ["chip", "labels", "name"] }],
      // Panels is the last icon of its group: its 24 px and the rule.
      [base + TEXT.nameFloor - 74, { fold: [...all, "terminals", "fullscreen", "panels"], squeeze: ["chip", "labels", "name"] }],
      [LEAST + TEXT.nameFloor, { fold: [...all, "terminals", "fullscreen", "panels"], squeeze: ["chip", "labels", "name"] }],
      [LEAST + TEXT.nameFloor - 1, { fold: [...all, "terminals", "fullscreen", "panels"], squeeze: ["chip", "labels", "name", "free"] }],
    ];
    for (const [width, want] of steps) expect(fitBar(items, TEXT, width, RULE), `at ${width}`).toEqual(want);
  });

  it("an icon held for attention folds in the second tier, after the name reached its floor and before the switcher", () => {
    const items = real(true);
    // fit 24 | terminals 40 | fullscreen 24 panels 24 | more 24 close 24, three rules: 187 px of icons.
    const base = 187 + TEXT.fixed;
    expect(fitBar(items, TEXT, base + TEXT.labels + TEXT.name, RULE)).toEqual({ fold: TIER_ONE, squeeze: [] });
    expect(fitBar(items, TEXT, base + TEXT.name, RULE)).toEqual({ fold: TIER_ONE, squeeze: ["chip", "labels"] });
    expect(fitBar(items, TEXT, base + TEXT.nameFloor, RULE)).toEqual({ fold: TIER_ONE, squeeze: ["chip", "labels", "name"] });
    expect(fitBar(items, TEXT, base + TEXT.nameFloor - 1, RULE)).toEqual({ fold: [...TIER_ONE, "fit"], squeeze: ["chip", "labels", "name"] });
    expect(fitBar(items, TEXT, base + TEXT.nameFloor - 34, RULE)).toEqual({ fold: [...TIER_ONE, "fit", "terminals"], squeeze: ["chip", "labels", "name"] });
  });

  it.each([196, 230, 262, 294, 319, 334])("a %i px bar fits, with and without a held Fit, and More and Close are in it", (width) => {
    for (const held of [false, true]) {
      const items = real(held);
      const fit = fitBar(items, TEXT, width, RULE);
      expect(taken(items, fit), `held ${held}`).toBeLessThanOrEqual(width);
      expect(fit.fold).not.toContain("more");
      expect(fit.fold).not.toContain("close");
    }
  });

  it("the reported widths: what each one keeps, with a held Fit and without", () => {
    const at = (width: number, held: boolean): string => {
      const fit = fitBar(real(held), TEXT, width, RULE);
      return `${fit.fold.slice(TIER_ONE.length).join(" ")} | ${fit.squeeze.join(" ")}`;
    };
    // Without Fit the switcher, Full screen, Panels, More and Close take 154 px, the text at its floor
    // 181: 335 px is the narrowest bar that keeps them all. A held Fit asks for 33 more.
    expect(at(368, true)).toBe(" | chip labels name");
    expect(at(367, true)).toBe("fit | chip labels name");
    expect(at(335, true)).toBe("fit | chip labels name");
    expect(at(335, false)).toBe("fit | chip labels name");
    expect(at(334, true)).toBe("fit terminals | chip labels name");
    expect(at(334, false)).toBe("fit terminals | chip labels name");
    expect(at(319, true)).toBe("fit terminals | chip labels name");
    expect(at(294, true)).toBe("fit terminals | chip labels name");
    expect(at(262, true)).toBe("fit terminals fullscreen | chip labels name");
    expect(at(230, true)).toBe("fit terminals fullscreen panels | chip labels name");
    expect(at(196, true)).toBe("fit terminals fullscreen panels | chip labels name free");
    expect(at(196, false)).toBe("fit terminals fullscreen panels | chip labels name free");
  });

  it("at EVERY width the shown icons and the text that is left fit the bar, down to the least a bar can be", () => {
    for (const held of [false, true]) {
      const items = real(held);
      for (let width = LEAST; width <= 760; width += 1) {
        const fit = fitBar(items, TEXT, width, RULE);
        expect(taken(items, fit), `held ${held} at ${width}`).toBeLessThanOrEqual(width);
      }
      // Below that nothing more can give: the answer is the last step, and still never More or Close.
      const least = fitBar(items, TEXT, LEAST - 1, RULE);
      expect(least.squeeze).toEqual(["chip", "labels", "name", "free"]);
      expect(items.filter((it) => !least.fold.includes(it.id)).map((it) => it.id)).toEqual(["more", "close"]);
    }
  });

  it("the tiers never mix: a second-tier step is taken only when every first-tier icon has folded, and each step only after the one before", () => {
    for (const held of [false, true]) {
      const items = real(held);
      const tierOne = items.filter((it) => it.keep > 0 && it.hold !== true).map((it) => it.id);
      for (let width = 0; width <= 760; width += 1) {
        const { fold, squeeze } = fitBar(items, TEXT, width, RULE);
        const has = (id: string): boolean => fold.includes(id);
        const where = `held ${held} at ${width}`;
        if (squeeze.length > 0 || has("terminals") || has("fullscreen") || has("panels") || (held && has("fit"))) {
          expect(tierOne.every(has), where).toBe(true);
        }
        if (squeeze.includes("labels")) expect(squeeze, where).toContain("chip");
        if (squeeze.includes("name")) expect(squeeze, where).toContain("labels");
        if (held && has("fit")) expect(squeeze, where).toContain("name");
        if (has("terminals")) expect(squeeze, where).toContain("name");
        if (held && has("terminals")) expect(has("fit"), where).toBe(true);
        if (has("fullscreen")) expect(has("terminals"), where).toBe(true);
        if (has("panels")) expect(has("fullscreen"), where).toBe(true);
        if (squeeze.includes("free")) expect(has("panels"), where).toBe(true);
        expect(has("more") || has("close"), where).toBe(false);
      }
    }
  });

  it("a wider bar never shows less: what is folded and given up only shrinks as the bar grows", () => {
    for (const held of [false, true]) {
      const items = real(held);
      let prev = fitBar(items, TEXT, 0, RULE);
      for (let width = 1; width <= 760; width += 1) {
        const next = fitBar(items, TEXT, width, RULE);
        expect(next.fold.every((id) => prev.fold.includes(id)), `fold at ${width}`).toBe(true);
        expect(next.squeeze.every((step) => prev.squeeze.includes(step)), `squeeze at ${width}`).toBe(true);
        prev = next;
      }
    }
  });

  it("the host's label chip goes first and alone: the harness word stays while that is enough", () => {
    const text: BarText = { ...TEXT, chip: 158 };
    const items = real(true);
    // fit | terminals | fullscreen panels | more close: 187 px of icons.
    const base = 187 + text.fixed + text.labels + text.name;
    expect(fitBar(items, text, base + text.chip, RULE)).toEqual({ fold: TIER_ONE, squeeze: [] });
    expect(fitBar(items, text, base + text.chip - 1, RULE)).toEqual({ fold: TIER_ONE, squeeze: ["chip"] });
    expect(fitBar(items, text, base, RULE)).toEqual({ fold: TIER_ONE, squeeze: ["chip"] });
    expect(fitBar(items, text, base - 1, RULE)).toEqual({ fold: TIER_ONE, squeeze: ["chip", "labels"] });
    for (let width = LEAST; width <= 900; width += 1) expect(taken(items, fitBar(items, text, width, RULE), text), `at ${width}`).toBeLessThanOrEqual(width);
  });

  it("a bar without a name or labels skips their steps' gain and still folds in order", () => {
    const bare: BarText = { fixed: 96, chip: 0, labels: 0, name: 0, nameFloor: 0 };
    const items = real(false);
    for (let width = 48 + bare.fixed; width <= 500; width += 1) {
      expect(taken(items, fitBar(items, bare, width, RULE), bare), `at ${width}`).toBeLessThanOrEqual(width);
    }
    expect(fitBar(items, bare, 48 + bare.fixed, RULE).fold.slice(-3)).toEqual(["terminals", "fullscreen", "panels"]);
  });
});

