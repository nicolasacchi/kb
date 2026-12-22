// DK-TERM-A - the desktop More menu's verbs: one order, one icon each, End last. The phone More sheet
// (`phone/MoreSheet.tsx`) does not export its row list (PH2 owns that file and did not), so the phone's order is
// pinned here as a literal, mapped to the desktop ids. If the sheet's order changes, this test is where the two
// are reconciled on purpose.

import { describe, expect, it } from "vitest";
import { Icon } from "@kb/ui/icons";
import {
  BAR_GROUPS,
  BAR_GUIDE,
  BAR_VERBS,
  END_VERB,
  MORE_VERBS,
  MORE_VERB_IDS,
  VERBS_GROUP,
  VIEW_GROUP,
  barGroup,
  barTestId,
  barVerb,
  endLabel,
  type MoreVerbId,
} from "./moreVerbs";

// The phone sheet's rows, top to bottom (MoreSheet.tsx): Fit to phone, Release grid, Font size, Edit quick
// replies, Commands, Suggestions, host items, Full screen, Icon guide, End terminal. Only the verbs the desktop
// shares are listed, mapped to their desktop ids.
const PHONE_SHARED_ORDER: MoreVerbId[] = ["fit", "release", "commands", "fullscreen", "guide", "end"];
// The words both surfaces use for the same verb. Fit is "to window" on a desktop and "to phone" on a phone, and
// End reads "End"/"Remove" with the terminal's state, so those two are intentionally not compared.
const PHONE_LABELS: Partial<Record<MoreVerbId, string>> = {
  release: "Release grid",
  commands: "Commands",
  fullscreen: "Full screen",
  guide: "Icon guide",
};

describe("moreVerbs", () => {
  it("the desktop order: Conversation, Raw terminal, Fit, Release, Commands, Find, Expand output, Full screen, then View, then End alone", () => {
    expect(MORE_VERB_IDS).toEqual([
      "conversation",
      "raw",
      "fit",
      "release",
      "commands",
      "find",
      "expand",
      "fullscreen",
      "screenReader",
      "readouts",
      "guide",
      "end",
    ]);
    expect(VERBS_GROUP.map((v) => v.id)).toEqual(["conversation", "raw", "fit", "release", "commands", "find", "expand", "fullscreen"]);
    expect(VIEW_GROUP.map((v) => v.id)).toEqual(["screenReader", "readouts", "guide"]);
  });

  it("the verbs both surfaces share appear in the phone sheet's order, with the same words, and End is last on both", () => {
    const desktop = MORE_VERB_IDS.filter((id) => PHONE_SHARED_ORDER.includes(id));
    expect(desktop).toEqual(PHONE_SHARED_ORDER);
    for (const [id, label] of Object.entries(PHONE_LABELS)) {
      expect(MORE_VERBS.find((v) => v.id === id)!.label, id).toBe(label);
    }
    expect(MORE_VERB_IDS[MORE_VERB_IDS.length - 1]).toBe("end");
    expect(PHONE_SHARED_ORDER[PHONE_SHARED_ORDER.length - 1]).toBe("end");
  });

  it("every verb has a unique id and an icon; only End is destructive", () => {
    expect(new Set(MORE_VERB_IDS).size).toBe(MORE_VERB_IDS.length);
    for (const v of MORE_VERBS) expect(v.icon, v.id).toBeTruthy();
    expect(MORE_VERBS.filter((v) => v.tone === "danger").map((v) => v.id)).toEqual(["end"]);
    expect(END_VERB.tone).toBe("danger");
  });

  it("End says Remove for a stale or ended terminal and End otherwise", () => {
    expect(endLabel(false)).toBe("End");
    expect(endLabel(true)).toBe("Remove");
  });

});

describe("the title bar's icon toolbar (derived from the same list)", () => {
  it("every ACTION of the menu is a bar icon; the View settings and help stay in the menu only", () => {
    const inBar = BAR_VERBS.map((v) => v.id);
    for (const v of [...VERBS_GROUP, END_VERB]) expect(inBar, v.id).toContain(v.id);
    for (const v of VIEW_GROUP) expect(inBar, v.id).not.toContain(v.id);
  });

  it("the bar, left to right: view, grid, tools, window, end, then More and Close", () => {
    expect(BAR_VERBS.map((v) => v.id)).toEqual([
      "conversation",
      "raw",
      "fit",
      "release",
      "commands",
      "terminals",
      "find",
      "expand",
      "fullscreen",
      "panels",
      "end",
      "more",
      "close",
    ]);
    expect(BAR_GROUPS.map((g) => g.id)).toEqual(["view", "grid", "tools", "window", "end", "tail"]);
    // Every group's icons are contiguous and the groups come in the declared order.
    const order = BAR_GROUPS.map((g) => g.id);
    const seen = BAR_VERBS.map((v) => order.indexOf(v.bar.group));
    expect(seen).toEqual([...seen].sort((a, b) => a - b));
    expect(barGroup("tools").map((v) => v.id)).toEqual(["commands", "terminals", "find", "expand"]);
    expect(barGroup("tail").map((v) => v.id)).toEqual(["more", "close"]);
  });

  it("Close, More, Panels, Full screen (and the switcher, which has no menu row) never fold; the rest fold End first, Fit last", () => {
    const never = BAR_VERBS.filter((v) => v.bar.keep === 0).map((v) => v.id);
    expect(never.sort()).toEqual(["close", "fullscreen", "more", "panels", "terminals"]);
    const foldOrder = BAR_VERBS.filter((v) => v.bar.keep > 0)
      .sort((a, b) => b.bar.keep - a.bar.keep)
      .map((v) => v.id);
    expect(foldOrder).toEqual(["end", "expand", "release", "raw", "conversation", "find", "commands", "fit"]);
    // A strict order: no two foldable icons tie.
    const keeps = BAR_VERBS.filter((v) => v.bar.keep > 0).map((v) => v.bar.keep);
    expect(new Set(keeps).size).toBe(keeps.length);
    // Whatever can fold is a row of the menu, so folding never hides an action.
    for (const v of BAR_VERBS.filter((x) => x.bar.keep > 0)) expect(MORE_VERB_IDS, v.id).toContain(v.id);
  });

  it("no two icons the bar can show are the same glyph, pressed variants included", () => {
    const glyphs = BAR_VERBS.flatMap((v) => [v.icon, ...(v.bar.on ? [v.bar.on.icon] : [])]);
    expect(new Set(glyphs).size).toBe(glyphs.length);
    for (const g of glyphs) expect(Object.keys(Icon), g).toContain(g);
    // The pairs that used to be look-alikes each have a glyph of their own.
    expect(barVerb("fit").icon).not.toBe("Frame");
    expect(barVerb("expand").icon).not.toBe("Chevron");
    expect(barVerb("raw").icon).not.toBe(barVerb("terminals").icon);
  });

  it("a menu row and its bar icon are one verb: the same name and the same glyph", () => {
    for (const v of BAR_VERBS) {
      const row = MORE_VERBS.find((m) => m.id === v.id);
      if (row === undefined) continue;
      expect(v.label, v.id).toBe(row.label);
      expect(v.icon, v.id).toBe(row.icon);
    }
    expect(barVerb("end").tone).toBe("danger");
  });

  it("the buttons older tests and specs know keep their test ids; a new one is kb-term-bar-<id>", () => {
    const ids = Object.fromEntries(BAR_VERBS.map((v) => [v.id, barTestId(v)]));
    expect(ids).toMatchObject({
      fit: "kb-term-fit",
      release: "kb-term-release",
      commands: "kb-term-commands-btn",
      find: "kb-term-find-toggle",
      fullscreen: "kb-term-fullscreen",
      conversation: "kb-term-bar-conversation",
      raw: "kb-term-bar-raw",
      expand: "kb-term-bar-expand",
      end: "kb-term-bar-end",
    });
    expect(new Set(Object.values(ids)).size).toBe(BAR_VERBS.length);
  });

  it("the Icon guide lists every icon the bar can show, by the words the buttons use, and nothing else", () => {
    expect(BAR_GUIDE.map((g) => g.name)).toEqual([
      "Conversation",
      "Raw terminal",
      "Fit to window",
      "Release grid",
      "Commands",
      "Terminals",
      "Find",
      "Expand output",
      "Full screen",
      "Exit full screen",
      "Panels",
      "End",
      "More",
      "Close",
    ]);
    const glyphs = BAR_VERBS.flatMap((v) => [v.icon, ...(v.bar.on ? [v.bar.on.icon] : [])]);
    expect(BAR_GUIDE.map((g) => g.icon)).toEqual(glyphs);
    for (const g of BAR_GUIDE) expect(g.what.length, g.name).toBeGreaterThan(8);
  });
});
