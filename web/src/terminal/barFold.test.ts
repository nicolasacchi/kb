// TERMUI - the title bar's fold model: widths in, the folded ids out.
import { describe, expect, it } from "vitest";
import { fitBar, foldBar, foldTakes, layBar, toolsWidth, type BarFit, type BarLay, type BarRoom, type BarText, type FoldItem } from "./barFold";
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
    const real = BAR_VERBS.map((v): FoldItem => ({ ...item(v.id, v.bar.group, v.bar.keep), unit: v.bar.unit, hold: v.id === "fit" }));
    // Without the hold Fit is the last to fold; with it Fit is not in the order at all.
    expect(foldBar(real, 0, RULE)).toEqual(["end", "expand", "release", "fontDown", "fontUp", "find", "commands"]);
    expect(foldBar(real, -100, RULE)).not.toContain("fit");
    // The others fold exactly as before, one sooner where Fit's width is now always taken.
    const noFit = real.filter((i) => i.id !== "fit");
    const room = toolsWidth(real, RULE) - 24;
    expect(foldBar(real, room, RULE)).toEqual(foldBar(noFit, room - 24 - RULE, RULE));
    // A hold that ends gives the icon back to its keep number.
    expect(foldBar(real.map((i) => ({ ...i, hold: false })), 0, RULE).at(-1)).toBe("fit");
  });

  describe("the real bar", () => {
    const real = BAR_VERBS.map((v): FoldItem => ({ ...item(v.id, v.bar.group, v.bar.keep, v.id === "terminals" ? 28 : 24), unit: v.bar.unit }));
    // What folds in one step: an icon, or the two text sizes together.
    const STEPS = [["end"], ["expand"], ["release"], ["fontDown", "fontUp"], ["find"], ["commands"], ["fit"]];

    it("End goes first; then Expand, Release, the text pair, Find, Commands; Fit is the last ordinary icon to fold", () => {
      expect(foldBar(real, 0, RULE)).toEqual(STEPS.flat());
      expect(foldBar(real, toolsWidth(real, RULE), RULE)).toEqual([]);
      // Conversation, the switcher, Full screen, Panels, More and Close are not the first tier's to fold.
      for (const id of ["conversation", "terminals", "fullscreen", "panels", "more", "close"]) expect(foldBar(real, -100, RULE)).not.toContain(id);
    });

    it("one step at a time as the room shrinks", () => {
      for (let n = 1; n <= STEPS.length; n++) {
        const gone = STEPS.slice(0, n).flat();
        const room = toolsWidth(real.filter((i) => !gone.includes(i.id)), RULE);
        expect(foldBar(real, room, RULE), `room ${room}`).toEqual(gone);
        expect(foldBar(real, room + 1, RULE).length, `room ${room + 1}`).toBeLessThanOrEqual(gone.length);
      }
    });

    it("the two text sizes fold as ONE unit: at no width is one letter in the bar without the other", () => {
      for (let room = -10; room <= toolsWidth(real, RULE) + 10; room += 1) {
        const folded = foldBar(real, room, RULE);
        expect(folded.includes("fontDown"), `room ${room}`).toBe(folded.includes("fontUp"));
      }
      // The step frees both icons and their group's rule at once, also when one of them alone would have been enough.
      const before = toolsWidth(real.filter((i) => !["end", "expand", "release"].includes(i.id)), RULE);
      expect(foldBar(real, before - 1, RULE)).toEqual(["end", "expand", "release", "fontDown", "fontUp"]);
      // In the answer they are in bar order.
      const at = foldBar(real, 0, RULE);
      expect(at.indexOf("fontUp")).toBe(at.indexOf("fontDown") + 1);
    });

    it("a unit is one step whatever its size and wherever its icons sit; an icon alone is its own unit", () => {
      const bar = [item("a", "g1", 3), { ...item("b", "g1", 2), unit: "pair" }, item("c", "g2", 4), { ...item("d", "g2", 2), unit: "pair" }, item("x", "tail", 0)];
      // c (4) first, then a (3), then the pair (2) together, in bar order.
      expect(foldBar(bar, 0, RULE)).toEqual(["c", "a", "b", "d"]);
      const all = toolsWidth(bar, RULE);
      expect(foldBar(bar, all - 1, RULE)).toEqual(["c"]);
      expect(foldBar(bar, all - 25, RULE)).toEqual(["c", "a"]);
      // One px short after that: both b and d go, though one alone would have freed enough.
      expect(foldBar(bar, all - 49, RULE)).toEqual(["c", "a", "b", "d"]);
      // A held icon of a unit holds only itself out of the step.
      expect(foldBar(bar.map((i) => (i.id === "b" ? { ...i, hold: true } : i)), 0, RULE)).toEqual(["c", "a", "d"]);
    });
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
      unit: v.bar.unit,
      hold: held && v.id === "fit",
    }));
  /** What the first tier folds before Fit, then every ordinary icon, then what it folds around a held Fit. */
  const TIER_ONE = ["end", "expand", "release", "fontDown", "fontUp", "find", "commands"];
  const ALL_ONE = [...TIER_ONE, "fit"];
  const HELD_ONE = TIER_ONE;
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
    const all = ALL_ONE;
    const rest = toolsWidth(items.filter((it) => !all.includes(it.id)), RULE) + TEXT.fixed + TEXT.labels + TEXT.name;
    expect(fitBar(items, TEXT, rest, RULE)).toEqual({ fold: all, squeeze: [] });
  });

  it("then gives up, in order: the chip, the labels, the name down to its floor, Conversation, the switcher, Full screen, Panels, the name's floor", () => {
    const items = real(false);
    const all = ALL_ONE;
    // conversation 24 | terminals 40 | fullscreen 24 panels 24 | more 24 close 24, three rules: 187 px of icons.
    const base = 187 + TEXT.fixed;
    const steps: Array<[number, BarFit]> = [
      [base + TEXT.labels + TEXT.name, { fold: all, squeeze: [] }],
      [base + TEXT.labels + TEXT.name - 1, { fold: all, squeeze: ["chip", "labels"] }],
      [base + TEXT.name, { fold: all, squeeze: ["chip", "labels"] }],
      [base + TEXT.name - 1, { fold: all, squeeze: ["chip", "labels", "name"] }],
      // Conversation is still in the bar with the name at its floor: every other give is used up first.
      [base + TEXT.nameFloor, { fold: all, squeeze: ["chip", "labels", "name"] }],
      // Then it goes, alone in its group, with its rule: 33 px.
      [base + TEXT.nameFloor - 1, { fold: [...all, "conversation"], squeeze: ["chip", "labels", "name"] }],
      [base + TEXT.nameFloor - 33, { fold: [...all, "conversation"], squeeze: ["chip", "labels", "name"] }],
      // The switcher goes with its rule: 49 px.
      [base + TEXT.nameFloor - 34, { fold: [...all, "conversation", "terminals"], squeeze: ["chip", "labels", "name"] }],
      [base + TEXT.nameFloor - 82, { fold: [...all, "conversation", "terminals"], squeeze: ["chip", "labels", "name"] }],
      [base + TEXT.nameFloor - 83, { fold: [...all, "conversation", "terminals", "fullscreen"], squeeze: ["chip", "labels", "name"] }],
      [base + TEXT.nameFloor - 106, { fold: [...all, "conversation", "terminals", "fullscreen"], squeeze: ["chip", "labels", "name"] }],
      // Panels is the last icon of its group: its 24 px and the rule.
      [base + TEXT.nameFloor - 107, { fold: [...all, "conversation", "terminals", "fullscreen", "panels"], squeeze: ["chip", "labels", "name"] }],
      [LEAST + TEXT.nameFloor, { fold: [...all, "conversation", "terminals", "fullscreen", "panels"], squeeze: ["chip", "labels", "name"] }],
      [LEAST + TEXT.nameFloor - 1, { fold: [...all, "conversation", "terminals", "fullscreen", "panels"], squeeze: ["chip", "labels", "name", "free"] }],
    ];
    for (const [width, want] of steps) expect(fitBar(items, TEXT, width, RULE), `at ${width}`).toEqual(want);
  });

  it("an icon held for attention folds in the second tier, after the name reached its floor and before Conversation", () => {
    const items = real(true);
    // conversation 24 | fit 24 | terminals 40 | fullscreen 24 panels 24 | more 24 close 24, four rules: 220 px of icons.
    const base = 220 + TEXT.fixed;
    expect(fitBar(items, TEXT, base + TEXT.labels + TEXT.name, RULE)).toEqual({ fold: HELD_ONE, squeeze: [] });
    expect(fitBar(items, TEXT, base + TEXT.name, RULE)).toEqual({ fold: HELD_ONE, squeeze: ["chip", "labels"] });
    expect(fitBar(items, TEXT, base + TEXT.nameFloor, RULE)).toEqual({ fold: HELD_ONE, squeeze: ["chip", "labels", "name"] });
    expect(fitBar(items, TEXT, base + TEXT.nameFloor - 1, RULE)).toEqual({ fold: [...HELD_ONE, "fit"], squeeze: ["chip", "labels", "name"] });
    // Conversation outlasts the held Fit: it goes one step later, and the switcher after it.
    expect(fitBar(items, TEXT, base + TEXT.nameFloor - 33, RULE)).toEqual({ fold: [...HELD_ONE, "fit"], squeeze: ["chip", "labels", "name"] });
    expect(fitBar(items, TEXT, base + TEXT.nameFloor - 34, RULE)).toEqual({ fold: [...HELD_ONE, "fit", "conversation"], squeeze: ["chip", "labels", "name"] });
    expect(fitBar(items, TEXT, base + TEXT.nameFloor - 67, RULE)).toEqual({ fold: [...HELD_ONE, "fit", "conversation", "terminals"], squeeze: ["chip", "labels", "name"] });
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
      // Beyond the ordinary icons: Fit (ordinary, or held and folded all the same) and the icons that fold last.
      return `${fit.fold.filter((id) => !HELD_ONE.includes(id)).join(" ")} | ${fit.squeeze.join(" ")}`;
    };
    // Conversation, the switcher, Full screen, Panels, More and Close take 187 px, the text at its
    // floor 181: 368 px is the narrowest bar that keeps them all. A held Fit asks for 33 more.
    expect(at(401, true)).toBe(" | chip labels name");
    expect(at(400, true)).toBe("fit | chip labels name");
    expect(at(368, true)).toBe("fit | chip labels name");
    expect(at(368, false)).toBe("fit | chip labels name");
    // One px less and Conversation goes, held Fit or not; it is 335 px before the switcher does.
    expect(at(367, true)).toBe("fit conversation | chip labels name");
    expect(at(367, false)).toBe("fit conversation | chip labels name");
    expect(at(335, true)).toBe("fit conversation | chip labels name");
    expect(at(334, true)).toBe("fit conversation terminals | chip labels name");
    expect(at(319, true)).toBe("fit conversation terminals | chip labels name");
    expect(at(294, true)).toBe("fit conversation terminals | chip labels name");
    expect(at(262, true)).toBe("fit conversation terminals fullscreen | chip labels name");
    expect(at(230, true)).toBe("fit conversation terminals fullscreen panels | chip labels name");
    expect(at(196, true)).toBe("fit conversation terminals fullscreen panels | chip labels name free");
    expect(at(196, false)).toBe("fit conversation terminals fullscreen panels | chip labels name free");
  });

  it("Conversation is in every bar of 368 px or more here, with a held Fit or without", () => {
    for (const held of [false, true]) {
      for (let width = 368; width <= 900; width += 1) expect(fitBar(real(held), TEXT, width, RULE).fold, `held ${held} at ${width}`).not.toContain("conversation");
    }
    // 480 px, the narrowest pane: Conversation stays; the held Fit stays too.
    expect(fitBar(real(true), TEXT, 480, RULE).fold).toEqual(HELD_ONE);
    expect(fitBar(real(false), TEXT, 480, RULE).fold).toEqual(ALL_ONE);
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
        if (squeeze.length > 0 || has("conversation") || has("terminals") || has("fullscreen") || has("panels") || (held && has("fit"))) {
          expect(tierOne.every(has), where).toBe(true);
        }
        if (squeeze.includes("labels")) expect(squeeze, where).toContain("chip");
        if (squeeze.includes("name")) expect(squeeze, where).toContain("labels");
        if (held && has("fit")) expect(squeeze, where).toContain("name");
        if (has("conversation")) expect(squeeze, where).toContain("name");
        if (held && has("conversation")) expect(has("fit"), where).toBe(true);
        if (has("terminals")) expect(has("conversation"), where).toBe(true);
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
    // conversation | fit | terminals | fullscreen panels | more close: 220 px of icons.
    const base = 220 + text.fixed + text.labels + text.name;
    expect(fitBar(items, text, base + text.chip, RULE)).toEqual({ fold: HELD_ONE, squeeze: [] });
    expect(fitBar(items, text, base + text.chip - 1, RULE)).toEqual({ fold: HELD_ONE, squeeze: ["chip"] });
    expect(fitBar(items, text, base, RULE)).toEqual({ fold: HELD_ONE, squeeze: ["chip"] });
    expect(fitBar(items, text, base - 1, RULE)).toEqual({ fold: HELD_ONE, squeeze: ["chip", "labels"] });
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

describe("foldTakes: does this change of the fold take an icon out of the bar", () => {
  it("is true only for an icon that folds now and had not before", () => {
    expect(foldTakes([], ["end", "find"], "find")).toBe(true);
    expect(foldTakes(["end"], ["end", "find"], "find")).toBe(true);
    // Folded already: it was not in the bar to lose.
    expect(foldTakes(["end", "find"], ["end", "find", "fit"], "find")).toBe(false);
    // Still in the bar, or coming back to it.
    expect(foldTakes(["end"], ["end", "find"], "panels")).toBe(false);
    expect(foldTakes(["end", "find"], ["end"], "find")).toBe(false);
    expect(foldTakes([], [], "find")).toBe(false);
  });

  it("is false without an icon: focus was somewhere else", () => {
    expect(foldTakes([], ["end", "find"], null)).toBe(false);
  });
});

describe("layBar: who gets the room that is left, and what an open Find does", () => {
  // The same bar as above, with the pieces that only get what is left: four status chips, a name
  // whose whole text is 280 px, a project and a program title.
  const real = (held = false): FoldItem[] =>
    BAR_VERBS.map((v) => ({ id: v.id, group: v.bar.group, width: v.id === "terminals" ? 40 : 24, keep: v.bar.keep, unit: v.bar.unit, last: v.bar.last, hold: held && v.id === "fit" }));
  const ROOM: BarRoom = {
    fixed: 104,
    chip: 0,
    labels: 32,
    name: 170,
    nameFloor: 77,
    nameFull: 280,
    chips: [96, 62, 50, 110],
    project: { min: 36, full: 60 },
    title: { min: 70, full: 190 },
  };
  const ICONS = toolsWidth(real(), RULE);
  /** The bar with every icon and the text at its first-tier room: nothing left over. */
  const TIGHT = ICONS + ROOM.fixed + ROOM.labels + ROOM.name;
  /** What the answer takes: icons shown, text at its stage, and every piece it lets in at the least it was promised. */
  const taken = (items: readonly FoldItem[], lay: BarLay, room: BarRoom): number => {
    if (lay.find === "over") return 0;
    const name = lay.squeeze.includes("free") ? 0 : lay.squeeze.includes("name") ? room.nameFloor : room.name;
    const labels = lay.squeeze.includes("labels") ? 0 : room.labels;
    const chip = lay.squeeze.includes("chip") ? 0 : room.chip;
    const chips = (room.chips ?? []).slice(0, lay.chips ?? 0).reduce((a, b) => a + b, 0);
    const project = room.project && !lay.drop.includes("project") ? room.project.min : 0;
    const title = room.title && !lay.drop.includes("title") ? room.title.min : 0;
    const find = room.find ? room.find.floor + (lay.note === "full" ? room.find.note : 0) : 0;
    return toolsWidth(items.filter((it) => !lay.fold.includes(it.id)), RULE) + room.fixed + find + chip + labels + name + chips + project + title;
  };

  it("with nothing left over no chip shows and the project and the program title are dropped: no blank box", () => {
    expect(layBar(real(), ROOM, TIGHT, RULE)).toEqual({ fold: [], squeeze: [], chips: 0, drop: ["project", "title"], find: null, note: "short" });
  });

  it("the room left goes to the chips first, each whole and from the left; the first that does not fit ends the row", () => {
    const at = (extra: number): number | null => layBar(real(), ROOM, TIGHT + extra, RULE).chips;
    expect(at(95)).toBe(0);
    expect(at(96)).toBe(1);
    expect(at(96 + 61)).toBe(1);
    expect(at(96 + 62)).toBe(2);
    expect(at(96 + 62 + 50)).toBe(3);
    expect(at(96 + 62 + 50 + 109)).toBe(3);
    expect(at(96 + 62 + 50 + 110)).toBe(4);
    // A later chip that would fit does not jump the queue past one that does not.
    expect(layBar(real(), { ...ROOM, chips: [200, 20] }, TIGHT + 100, RULE).chips).toBe(0);
  });

  it("the state's caption comes before the chips: below its least it is dropped, from there it is cut, and only beside a whole one does a chip show", () => {
    const room: BarRoom = { ...ROOM, caption: { min: 88, full: 130 } };
    const at = (extra: number): [boolean, number | null] => {
      const lay = layBar(real(), room, TIGHT + extra, RULE);
      return [lay.drop.includes("caption"), lay.chips];
    };
    expect(at(0)).toEqual([true, 0]);
    expect(at(87)).toEqual([true, 0]);
    expect(at(88)).toEqual([false, 0]);
    expect(at(130 + 95)).toEqual([false, 0]);
    expect(at(130 + 96)).toEqual([false, 1]);
    // It costs no icon, and in the second tier it has no room at all.
    for (let width = 0; width <= 900; width += 7) expect(layBar(real(), room, width, RULE).fold, `at ${width}`).toEqual(layBar(real(), ROOM, width, RULE).fold);
    expect(layBar(real(), room, 104 + 187 + 100, RULE).drop).toEqual(["caption", "project", "title"]);
  });

  it("what the chips leave goes to the name up to its whole width, BEFORE the project gets any: a cut name never sits beside blank room", () => {
    const chips = 96 + 62 + 50 + 110;
    const grow = 280 - 170;
    const at = (extra: number): string => layBar(real(), ROOM, TIGHT + chips + extra, RULE).drop.join(" ");
    // Up to here every spare px is the name's.
    expect(at(grow + 35)).toBe("project title");
    // The project's least fits: it shows; the title still has nothing.
    expect(at(grow + 36)).toBe("title");
    expect(at(grow + 60 + 69)).toBe("title");
    // Now the title's least fits too.
    expect(at(grow + 60 + 70)).toBe("");
  });

  it("a piece shorter than its least shows at its own width", () => {
    const room: BarRoom = { ...ROOM, chips: [], nameFull: 170, project: { min: 36, full: 20 }, title: undefined };
    expect(layBar(real(), room, TIGHT + 19, RULE).drop).toEqual(["project"]);
    expect(layBar(real(), room, TIGHT + 20, RULE).drop).toEqual([]);
  });

  it("once an icon has folded or the text gave something up, chips and pieces get only what is really left", () => {
    // One icon folded: at most a rule and an icon's width are spare, less than the first chip.
    const one = layBar(real(), ROOM, TIGHT - 1, RULE);
    expect(one.fold).toEqual(["end"]);
    expect(one.chips).toBe(0);
    expect(one.drop).toEqual(["project", "title"]);
    // The labels are gone: so is the project, whatever is left.
    const squeezed = layBar(real(), ROOM, 104 + 187 + 170, RULE);
    expect(squeezed.squeeze).toEqual(["chip", "labels"]);
    expect(squeezed.drop).toContain("project");
    // The name is below its 22ch: nothing else gets room.
    const floor = layBar(real(), ROOM, 104 + 187 + 100, RULE);
    expect(floor.squeeze).toEqual(["chip", "labels", "name"]);
    expect(floor.chips).toBe(0);
    expect(floor.drop).toEqual(["project", "title"]);
  });

  it("a bar that told no chips or pieces leaves them to the stylesheet", () => {
    const bare: BarText = { fixed: 104, chip: 0, labels: 32, name: 170, nameFloor: 77 };
    expect(layBar(real(), bare, 2000, RULE)).toEqual({ fold: [], squeeze: [], chips: null, drop: [], find: null, note: "short" });
    // And it agrees with fitBar on the icons and the text's steps at every width.
    for (let width = 0; width <= 700; width += 7) {
      const lay = layBar(real(true), bare, width, RULE);
      expect({ fold: lay.fold, squeeze: lay.squeeze }, `at ${width}`).toEqual(fitBar(real(true), bare, width, RULE));
    }
  });

  it("at EVERY width what is let in fits the bar", () => {
    for (const held of [false, true]) {
      for (let width = 48 + ROOM.fixed; width <= 1400; width += 1) {
        const lay = layBar(real(held), ROOM, width, RULE);
        expect(taken(real(held), lay, ROOM), `held ${held} at ${width}`).toBeLessThanOrEqual(width);
      }
    }
  });

  describe("an open Find", () => {
    // The box at its floor: an 8em input, the note's number, three buttons, the gaps (216 px with its
    // own gap); the note's words add 52.
    const FIND = { floor: 216, note: 52 };
    const OPEN: BarRoom = { ...ROOM, find: FIND };
    /** The narrowest bar that still holds Find inline: every ordinary icon folded, the labels gone, the name at its floor. */
    const INLINE_LEAST = 187 + ROOM.fixed + FIND.floor + ROOM.nameFloor;

    it("sits inline while its floor fits beside the bar's content, and counts as text that is never given up", () => {
      const wide = layBar(real(), OPEN, TIGHT + FIND.floor, RULE);
      expect(wide).toMatchObject({ fold: [], squeeze: [], find: "inline", note: "short" });
      expect(layBar(real(), OPEN, TIGHT + FIND.floor - 1, RULE)).toMatchObject({ fold: ["end"], find: "inline" });
      expect(layBar(real(), OPEN, INLINE_LEAST, RULE)).toMatchObject({ squeeze: ["chip", "labels", "name"], find: "inline", note: "short" });
    });

    it("takes the whole bar over the moment that floor no longer fits: the icons that fold last never fold for it", () => {
      const over = layBar(real(), OPEN, INLINE_LEAST - 1, RULE);
      expect(over.find).toBe("over");
      // Nothing is folded or given up: the bar comes back as it was when Find closes.
      expect(over.fold).toEqual([]);
      expect(over.squeeze).toEqual([]);
      expect(over.drop).toEqual([]);
      for (let width = 0; width <= 1400; width += 1) {
        const lay = layBar(real(), OPEN, width, RULE);
        expect(lay.find, `at ${width}`).toBe(width >= INLINE_LEAST ? "inline" : "over");
        if (lay.find === "inline") {
          for (const id of ["conversation", "terminals", "fullscreen", "panels", "more", "close"]) expect(lay.fold, `${id} at ${width}`).not.toContain(id);
          expect(lay.squeeze, `at ${width}`).not.toContain("free");
          expect(taken(real(), lay, OPEN), `at ${width}`).toBeLessThanOrEqual(width);
        }
      }
    });

    it("an icon held for attention folds before Find takes the bar, not after", () => {
      const held = real(true);
      // With Fit held the inline least is the same: Fit folds for it (220 px of icons become 187).
      expect(layBar(held, OPEN, INLINE_LEAST + 33, RULE)).toMatchObject({ find: "inline", squeeze: ["chip", "labels", "name"] });
      expect(layBar(held, OPEN, INLINE_LEAST + 33, RULE).fold).not.toContain("fit");
      expect(layBar(held, OPEN, INLINE_LEAST, RULE).fold).toContain("fit");
      expect(layBar(held, OPEN, INLINE_LEAST, RULE).find).toBe("inline");
      expect(layBar(held, OPEN, INLINE_LEAST - 1, RULE).find).toBe("over");
    });

    it("the reported widths: 196 to 464 px bars give Find the bar, 614 and wider keep it inline", () => {
      const at = (width: number): string => layBar(real(), OPEN, width, RULE).find ?? "closed";
      expect([196, 214, 254, 294, 334, 464].map(at)).toEqual(["over", "over", "over", "over", "over", "over"]);
      expect([614, 774, 1254].map(at)).toEqual(["inline", "inline", "inline"]);
      expect(layBar(real(), ROOM, 196, RULE).find).toBeNull();
    });

    it("the note keeps its words only while nothing else had to give, inline; with the whole bar, whenever they fit", () => {
      const clear = TIGHT + FIND.floor;
      expect(layBar(real(), OPEN, clear + FIND.note - 1, RULE).note).toBe("short");
      const full = layBar(real(), OPEN, clear + FIND.note, RULE);
      expect(full.note).toBe("full");
      // The words come before the first chip.
      expect(full.chips).toBe(0);
      expect(layBar(real(), OPEN, clear + FIND.note + 96, RULE).chips).toBe(1);
      // One icon folded: the number alone, however much is spare.
      expect(layBar(real(), OPEN, clear - 1, RULE).note).toBe("short");
      // Over: the bar is Find's.
      expect(layBar(real(), OPEN, FIND.floor + FIND.note, RULE)).toMatchObject({ find: "over", note: "full" });
      expect(layBar(real(), OPEN, FIND.floor + FIND.note - 1, RULE)).toMatchObject({ find: "over", note: "short" });
    });

    it("what Find shows never changes the decision by more than its own width: 0, 18 and 1234 matches", () => {
      // The note's number is part of the floor: a longer one moves the takeover point by exactly its width.
      for (const lead of [0, 14, 28]) {
        const room: BarRoom = { ...ROOM, find: { floor: 202 + lead, note: 52 } };
        const least = 187 + ROOM.fixed + 202 + lead + ROOM.nameFloor;
        expect(layBar(real(), room, least, RULE).find, `lead ${lead}`).toBe("inline");
        expect(layBar(real(), room, least - 1, RULE).find, `lead ${lead}`).toBe("over");
      }
    });
  });
});

